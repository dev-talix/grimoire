//! Per-familiar switches on the home Mac. No tool calls or credentials travel over the link.

use super::{valid_id, CallError, Link, CALL_TIMEOUT};
use crate::db::{Agent, Db};
use crate::{connectors, mac_apps, mailbox, skills};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Only switches the person changed, so saving won't overwrite an unrelated edit on the other Mac.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub(crate) struct ToolChanges {
    mac_apps: BTreeMap<String, bool>,
    sources: BTreeMap<String, mailbox::SourceChange>,
    connectors: BTreeMap<String, bool>,
    skills: BTreeMap<String, bool>,
}

pub(crate) enum Target<'a> {
    New(&'a Agent),
    Linked(&'a str),
    Local { agent: &'a Agent, switch: bool },
}

fn supports_tools(agent: &Agent) -> bool {
    agent.host.is_none() && !agent.provider.text_only()
}

const UNSUPPORTED: &str = "This familiar can't use Grimoire tools. Choose a familiar that runs on its home Mac with a tool-enabled provider.";

fn valid_choices(value: &Value) -> bool {
    let rows = |key: &str, valid: fn(&Value) -> bool| {
        value[key].as_array().is_some_and(|items| items.iter().all(|row| row["name"].is_string() && row["on"].is_boolean() && valid(row)))
    };
    rows("macApps", |r| r["id"].is_string() && r["description"].is_string())
        && rows("connectors", |r| r["id"].is_string() && r["signedIn"].is_boolean())
        && rows("skills", |_| true)
        && rows("sources", |r| {
            matches!(r["source"].as_str(), Some("gmail" | "slack"))
                && r["description"].is_string()
                && (r["account"].is_null() && r["on"] == false || serde_json::from_value::<mailbox::Account>(r["account"].clone()).is_ok())
        })
}

pub(super) fn choices(db: &Db, id: Option<&str>) -> Result<Value, String> {
    if let Some(id) = id {
        if !valid_id(id) || !supports_tools(&db.get_agent(id)?.ok_or("That familiar no longer exists.")?) {
            return Err(UNSUPPORTED.into());
        }
    }
    // Connector URLs, skill files, and the names of other familiars with access stay here.
    let connectors = connectors::list(db)?.into_iter().map(|c| json!({
        "id": c.id, "name": c.name, "signedIn": c.auth.is_some(), "on": c.agents.iter().any(|a| Some(a.as_str()) == id)
    })).collect::<Vec<_>>();
    let links = skills::links(db)?;
    let skills = skills::rows(db)?.into_iter().map(|s| json!({
        "name": s.name, "on": links.iter().any(|(name, a)| name == &s.name && Some(a.as_str()) == id)
    })).collect::<Vec<_>>();
    Ok(json!({
        "macApps": mac_apps::rows_for(db, id)?,
        "sources": mailbox::sources_for(db, id),
        "connectors": connectors,
        "skills": skills,
    }))
}

impl ToolChanges {
    pub(crate) fn events(&self) -> Vec<&'static str> {
        let mut events = Vec::new();
        if !self.connectors.is_empty() {
            events.push(connectors::CHANGED);
        }
        if !self.skills.is_empty() {
            events.push(skills::CHANGED);
        }
        events
    }

    /// Save the familiar and its switches together so a rejected grant leaves the chat intact.
    pub(crate) fn save(&self, db: &Db, target: Target<'_>) -> Result<(), String> {
        let id = match target {
            Target::New(agent) | Target::Local { agent, .. } => agent.id.as_str(),
            Target::Linked(id) => id,
        };
        let local = matches!(target, Target::Local { .. });
        if !valid_id(id) {
            return Err("Invalid familiar id.".into());
        }
        let review = |message: &str| {
            let action = if local { "Reopen the familiar's settings" } else { "Reload the tools" };
            format!("{message} {action} and review access.")
        };
        let _writing = (!self.skills.is_empty()).then(skills::writing);
        let accounts = (!self.sources.is_empty()).then(mailbox::updating).transpose()?;
        let problem = db.with(|c| {
            let tx = c.unchecked_transaction()?;
            match target {
                Target::New(agent) => Db::insert_agent_on(&tx, agent)?,
                Target::Local { agent, switch: false } => crate::db::save_settings(&tx, agent)?,
                Target::Local { agent, switch: true } => {
                    if !Db::switch_provider_on(&tx, agent)? {
                        return Ok(Some("This familiar is speaking in a room. Wait for it to finish before changing providers.".into()));
                    }
                }
                Target::Linked(_) => {}
            }
            let Some(agent) = Db::get_agent_on(&tx, id)? else { return Ok(Some("That familiar no longer exists.".into())) };
            if !supports_tools(&agent) {
                return Ok(Some(UNSUPPORTED.into()));
            }
            for (app, on) in &self.mac_apps {
                if mac_apps::App::parse(app).is_none() {
                    return Ok(Some(review("That Mac app isn't available.")));
                }
                if *on {
                    tx.execute("INSERT OR IGNORE INTO agent_mac_apps (agent_id, app) VALUES (?1, ?2)", params![id, app])?;
                } else {
                    tx.execute("DELETE FROM agent_mac_apps WHERE agent_id = ?1 AND app = ?2", params![id, app])?;
                }
            }
            for (connector, on) in &self.connectors {
                if *on {
                    // The home Mac also lets its owner select a connector before signing in.
                    let available = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM connectors WHERE id = ?1 AND (?2 OR auth IS NOT NULL))",
                        params![connector, local], |r| r.get::<_, bool>(0),
                    )?;
                    if !available {
                        return Ok(Some(review(if local { "A connector was removed." } else { "A connector was removed or signed out." })));
                    }
                    tx.execute("INSERT OR IGNORE INTO agent_connectors (agent_id, connector_id) VALUES (?1, ?2)", params![id, connector])?;
                } else {
                    tx.execute("DELETE FROM agent_connectors WHERE agent_id = ?1 AND connector_id = ?2", params![id, connector])?;
                }
            }
            for (skill, on) in &self.skills {
                if *on {
                    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM skills WHERE name = ?1)", [skill], |r| r.get::<_, bool>(0))? {
                        return Ok(Some(review("A skill was removed.")));
                    }
                    tx.execute("INSERT OR IGNORE INTO agent_skills (agent_id, skill) VALUES (?1, ?2)", params![id, skill])?;
                } else {
                    tx.execute("DELETE FROM agent_skills WHERE agent_id = ?1 AND skill = ?2", params![id, skill])?;
                }
            }
            if !self.sources.is_empty() && !mailbox::change_sources(&tx, id, &self.sources)? {
                return Ok(Some(review("A Gmail or Slack account changed.")));
            }
            tx.commit()?;
            Ok(None)
        })?;
        drop(accounts);
        if let Some(message) = problem {
            return Err(message);
        }
        if !self.skills.is_empty() {
            skills::sync(db);
        }
        Ok(())
    }
}

impl Link {
    pub(super) fn update_tools(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        let changes: ToolChanges = serde_json::from_slice(body).map_err(|_| "Check the tool choices.")?;
        changes.save(&self.db, Target::Linked(id))?;
        for event in changes.events() {
            self.ui.event(event, Value::Null);
        }
        Ok(json!({}))
    }

    pub(super) async fn tool_choices(&self, peer: &str, agent: Option<&str>) -> Result<Option<Value>, String> {
        let path = match agent {
            Some(id) if valid_id(id) => format!("/v1/familiars/{id}/tools"),
            Some(_) => return Err("Invalid familiar id.".into()),
            None => "/v1/familiar-tools".into(),
        };
        match self.peer_call(peer, "GET", &path, None, CALL_TIMEOUT).await {
            // Older peers still support creating a familiar without tools.
            Err(CallError::Refused(404, _)) => Ok(None),
            Err(error) => Err(self.explain(peer, error)),
            Ok(value) if valid_choices(&value) => Ok(Some(value)),
            Ok(_) => Err("The other Mac returned an invalid tool list.".into()),
        }
    }
}

#[tauri::command]
pub(crate) async fn link_familiar_tools(peer_id: String, agent_id: Option<String>) -> Result<Option<Value>, String> {
    super::running()?.tool_choices(&peer_id, agent_id.as_deref()).await
}

#[tauri::command]
pub(crate) async fn link_set_familiar_tools(agent_id: String, changes: ToolChanges) -> Result<(), String> {
    let (peer, id) = super::parse_remote(&agent_id).ok_or("Choose a familiar on a linked Mac.")?;
    let link = super::running()?;
    link.peer_call(peer, "POST", &format!("/v1/familiars/{id}/tools"), Some(&json!(changes)), CALL_TIMEOUT)
        .await.map_err(|error| link.explain(peer, error))?;
    Ok(())
}
