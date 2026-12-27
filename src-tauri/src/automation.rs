//! Chat changes to rituals require one approval each. Reminders never start a model turn.
use crate::approvals::{Decision, Request};
use crate::db::{now_ms, Db, Routine, Schedule};
use crate::routines::{self, RoutineInput};
use crate::{tools::Context, AppState};
use chrono::{DateTime, Local, TimeZone};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{Emitter, Manager, State};

pub const TOOL_NAMES: [&str; 3] = ["list_schedule", "schedule_ritual", "set_reminder"];

pub fn init(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS chat_reminders (
            id TEXT PRIMARY KEY,
            agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
            message TEXT NOT NULL,
            due_at INTEGER NOT NULL,
            delivered INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS chat_reminders_due ON chat_reminders(delivered, due_at);",
        )
    })
}

pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_schedule",
            "description": "List your own timed rituals and reminders with IDs and the current local time. Check before scheduling or changing anything.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        json!({
            "name": "schedule_ritual",
            "description": "Ask to run a prompt on a recurring schedule in your own chat. Use local time on this Mac. Supply name, prompt and schedule to create. For changes, use the id from list_schedule and just the fields to change, including enabled to pause or resume. Each change needs approval.",
            "inputSchema": {"type":"object","additionalProperties":false,"properties":{
                "id":{"type":"string"}, "name":{"type":"string","maxLength":60},
                "prompt":{"type":"string","maxLength":4000}, "enabled":{"type":"boolean"},
                "schedule":{"type":"object","description":"daily needs time HH:MM, optionally days (Monday 1 to Sunday 7, empty for every day). interval needs minutes.",
                    "properties":{"kind":{"enum":["daily","interval"]},"time":{"type":"string"},
                    "days":{"type":"array","items":{"type":"integer","minimum":1,"maximum":7}},
                    "minutes":{"type":"integer","minimum":5,"maximum":10080}},"required":["kind"]}
            }}
        }),
        json!({
            "name":"set_reminder",
            "description":"Ask for a one-time reminder on this Mac. It shows a message without calling a model. Supply message and either at (RFC3339 with offset) or inMinutes. To cancel use only cancelId from list_schedule.",
            "inputSchema":{"type":"object","additionalProperties":false,"properties":{
                "message":{"type":"string","maxLength":500},"at":{"type":"string"},
                "inMinutes":{"type":"integer","minimum":1},"cancelId":{"type":"string"}
            }}
        }),
    ]
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    id: String,
    agent_id: String,
    message: String,
    due_at: i64,
    delivered: bool,
}

fn reminders(db: &Db, caller: Option<&str>) -> Result<Vec<Reminder>, String> {
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,agent_id,message,due_at,delivered FROM chat_reminders
            WHERE ?1 IS NULL OR agent_id=?1 ORDER BY due_at",
        )?;
        let rows =
            stmt.query_map([caller], |r| Ok(Reminder { id: r.get(0)?, agent_id: r.get(1)?, message: r.get(2)?, due_at: r.get(3)?, delivered: r.get(4)? }))?;
        rows.collect()
    })
}

#[tauri::command]
pub fn list_reminders(state: State<AppState>) -> Result<Vec<Reminder>, String> {
    reminders(&state.db, None)
}

#[tauri::command]
pub fn dismiss_reminder(app: tauri::AppHandle, state: State<AppState>, id: String) -> Result<(), String> {
    state.db.with(|c| c.execute("DELETE FROM chat_reminders WHERE id=?1", [id]))?;
    state.scheduler.changed();
    let _ = app.emit("reminders_changed", ());
    Ok(())
}

type Alerts = Vec<(String, String)>;

// Claim before notifying. A missed alert still appears in Rituals until dismissed.
pub fn due(db: &Db, now: i64) -> Result<(Alerts, Option<i64>), String> {
    db.with(|c| {
        let mut stmt = c.prepare("UPDATE chat_reminders SET delivered=1 WHERE delivered=0 AND due_at<=?1 RETURNING agent_id,message")?;
        let messages = stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
        let next = c.query_row("SELECT MIN(due_at) FROM chat_reminders WHERE delivered=0", [], |r| r.get(0))?;
        Ok((messages, next))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReminderInput {
    message: Option<String>,
    at: Option<String>,
    in_minutes: Option<u32>,
    cancel_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Repeat {
    Daily {
        time: String,
        #[serde(default)]
        days: Vec<u8>,
    },
    Interval {
        minutes: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RitualInput {
    id: Option<String>,
    name: Option<String>,
    prompt: Option<String>,
    schedule: Option<Repeat>,
    enabled: Option<bool>,
}

enum Change {
    Ritual(RoutineInput, Option<Box<Routine>>),
    Remind(Reminder),
    Cancel(Reminder),
}

fn timed(db: &Db, caller: &str) -> Result<Vec<Routine>, String> {
    Ok(db.list_routines()?.into_iter().filter(|r| r.agent_id.as_deref() == Some(caller) && r.workflow_id.is_none() && !r.schedule.is_event()).collect())
}

fn prepare(db: &Db, caller: &str, tool: &str, args: Value, now: i64) -> Result<Change, String> {
    if tool == "set_reminder" {
        let input: ReminderInput = serde_json::from_value(args).map_err(|e| e.to_string())?;
        if let Some(id) = input.cancel_id {
            if input.message.is_some() || input.at.is_some() || input.in_minutes.is_some() {
                return Err("Use cancelId by itself.".into());
            }
            return reminders(db, Some(caller))?
                .into_iter()
                .find(|r| r.id == id && !r.delivered)
                .map(Change::Cancel)
                .ok_or_else(|| "No matching pending reminder.".into());
        }
        let message = input.message.unwrap_or_default().trim().to_string();
        if message.is_empty() || message.chars().count() > 500 {
            return Err("Give a reminder of 1 to 500 characters.".into());
        }
        let due_at = match (input.at, input.in_minutes) {
            (Some(at), None) => DateTime::parse_from_rfc3339(&at).map_err(|_| "Include the date, time and UTC offset.")?.timestamp_millis(),
            (None, Some(mins)) => now + i64::from(mins) * 60_000,
            _ => return Err("Give either at or inMinutes.".into()),
        };
        if due_at <= now {
            return Err("Pick a future time.".into());
        }
        return Ok(Change::Remind(Reminder { id: uuid::Uuid::new_v4().to_string(), agent_id: caller.into(), message, due_at, delivered: false }));
    }
    if tool != "schedule_ritual" {
        return Err("Unknown scheduling tool.".into());
    }
    let input: RitualInput = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let old = match &input.id {
        Some(id) => Some(timed(db, caller)?.into_iter().find(|r| r.id == *id).ok_or("No matching timed ritual.")?),
        None => None,
    };
    let name = input.name.or_else(|| old.as_ref().map(|r| r.name.clone())).unwrap_or_default().trim().to_string();
    let prompt = input.prompt.or_else(|| old.as_ref().map(|r| r.prompt.clone())).unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) || prompt.is_empty() || prompt.chars().count() > 4000 {
        return Err("Give a one-line name of 1 to 60 characters and a prompt of 1 to 4000 characters.".into());
    }
    let schedule = match input.schedule {
        Some(Repeat::Daily { time, mut days }) => {
            days.sort_unstable();
            days.dedup();
            Schedule::Daily { time, days }
        }
        Some(Repeat::Interval { minutes }) => Schedule::Interval { minutes },
        None => old.as_ref().ok_or("Give the schedule.")?.schedule.clone(),
    };
    routines::validate(&schedule)?;
    let enabled = input.enabled.unwrap_or_else(|| old.as_ref().is_none_or(|r| r.enabled));
    Ok(Change::Ritual(RoutineInput { id: input.id, agent_id: Some(caller.into()), workflow_id: None, name, prompt, schedule, enabled }, old.map(Box::new)))
}

impl Change {
    fn preview(&self) -> String {
        match self {
            Self::Ritual(r, old) => {
                let action = if old.is_none() { "Create" } else { "Update" };
                let status = if r.enabled { "Runs automatically" } else { "Paused" };
                let when = match &r.schedule {
                    Schedule::Daily { time, days } => {
                        let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                        let days =
                            if days.is_empty() { "Every day".into() } else { days.iter().map(|d| names[*d as usize - 1]).collect::<Vec<_>>().join(", ") };
                        format!("{days} at {time} on this Mac")
                    }
                    Schedule::Interval { minutes } => format!("Every {minutes} minutes"),
                    _ => unreachable!(),
                };
                format!("{action} ritual \"{}\". {status}.\n{when}\n{}", r.name, r.prompt)
            }
            Self::Remind(r) | Self::Cancel(r) => {
                let action = if matches!(self, Self::Cancel(_)) { "Cancel" } else { "Set" };
                let when = Local.timestamp_millis_opt(r.due_at).unwrap().format("%a %b %e, %Y at %H:%M:%S %:z");
                format!("{action} reminder for {when}\n{}", r.message)
            }
        }
    }

    fn apply(self, db: &Db, decision: Decision, now: i64) -> Result<String, String> {
        if decision != Decision::Once {
            return Err("Schedule change declined or timed out.".into());
        }
        match self {
            Self::Ritual(input, old) => {
                let saved = routines::save_checked(db, input, old.as_deref())?;
                Ok(format!("Saved ritual {} ({}).", saved.name, saved.id))
            }
            Self::Remind(r) => {
                if r.due_at <= now {
                    return Err("The reminder time passed before approval.".into());
                }
                db.with(|c| {
                    c.execute("INSERT INTO chat_reminders(id,agent_id,message,due_at) VALUES(?1,?2,?3,?4)", params![r.id, r.agent_id, r.message, r.due_at])
                })?;
                Ok(format!("Reminder set ({}).", r.id))
            }
            Self::Cancel(r) => {
                let changed = db.with(|c| c.execute("DELETE FROM chat_reminders WHERE id=?1 AND agent_id=?2 AND delivered=0", params![r.id, r.agent_id]))?;
                if changed == 0 {
                    return Err("Reminder already delivered or cancelled.".into());
                }
                Ok("Reminder cancelled.".into())
            }
        }
    }
}

pub async fn call(ctx: &Context, caller: &str, tool: &str, args: Value) -> Result<String, String> {
    if tool == "list_schedule" {
        return Ok(json!({"now":Local::now().to_rfc3339(),"rituals":timed(&ctx.db,caller)?,
            "reminders":reminders(&ctx.db,Some(caller))?})
        .to_string());
    }
    let change = prepare(&ctx.db, caller, tool, args, now_ms())?;
    let agent = ctx.db.get_agent(caller)?.ok_or("Unknown familiar.")?;
    let decision = ctx
        .approvals
        .ask(
            &ctx.app,
            Request {
                id: uuid::Uuid::new_v4().to_string(),
                agent_id: caller.into(),
                kind: "schedule",
                title: format!("{} wants to change your schedule", agent.name),
                detail: change.preview(),
                can_remember: false,
                secret: None,
            },
        )
        .await;
    if ctx.db.get_agent(caller)?.as_ref().is_none_or(|a| a.host.is_some() || a.provider != agent.provider || a.access != agent.access) {
        return Err("The familiar changed while waiting for approval.".into());
    }
    let event = if matches!(change, Change::Ritual(..)) { "routines_changed" } else { "reminders_changed" };
    let state = ctx.app.try_state::<AppState>().ok_or("The scheduler is starting. Try again.")?;
    let result = change.apply(&ctx.db, decision, now_ms())?;
    state.scheduler.changed();
    let _ = ctx.app.emit(event, ());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Agent, Avatar, Provider};

    fn setup() -> Db {
        let db = Db::open_in_memory().unwrap();
        init(&db).unwrap();
        for id in ["writer", "reader"] {
            db.insert_agent(&Agent {
                id: id.into(),
                name: id.into(),
                provider: Provider::Codex,
                model: None,
                workspace: "/tmp".into(),
                access: Access::Workspace,
                session_id: None,
                avatar: Avatar::for_seed(id),
                effort: None,
                active_model: None,
                coven_id: None,
                host: None,
                created_at: now_ms(),
            })
            .unwrap();
        }
        db
    }

    #[test]
    fn timed_ritual_requires_explicit_approval_and_stale_changes_fail() {
        let db = setup();
        let create = || {
            prepare(
                &db,
                "writer",
                "schedule_ritual",
                json!({
                    "name":"Weekly report","prompt":"Summarize the week","schedule":{"kind":"daily","days":[5],"time":"16:00"}
                }),
                0,
            )
            .unwrap()
        };
        assert!(create().preview().contains("Fri at 16:00"));
        assert!(create().apply(&db, Decision::Deny, 0).is_err());
        assert!(db.list_routines().unwrap().is_empty());
        create().apply(&db, Decision::Once, 0).unwrap();
        let id = timed(&db, "writer").unwrap()[0].id.clone();
        let pause = |caller| prepare(&db, caller, "schedule_ritual", json!({"id":id, "enabled":false}), 0);
        assert!(pause("reader").is_err());
        let stale = pause("writer").unwrap();
        pause("writer").unwrap().apply(&db, Decision::Once, 0).unwrap();
        assert!(!timed(&db, "writer").unwrap()[0].enabled);
        assert!(stale.apply(&db, Decision::Once, 0).is_err());
        assert!(prepare(&db, "writer", "schedule_ritual", json!({"id":id,"schedule":{"kind":"interval","minutes":2}}), 0).is_err());
        assert!(prepare(&db, "writer", "schedule_ritual", json!({"id":id,"schedule":{"kind":"webhook"}}), 0).is_err());
    }

    #[test]
    fn reminders_catch_up_once_and_cancellation_is_scoped() {
        let db = setup();
        let create = || prepare(&db, "writer", "set_reminder", json!({"message":"Check in","inMinutes":2}), 0).unwrap();
        assert!(create().apply(&db, Decision::Once, 120_000).is_err());
        create().apply(&db, Decision::Once, 0).unwrap();
        let id = &reminders(&db, Some("writer")).unwrap()[0].id;
        let cancel = |caller| prepare(&db, caller, "set_reminder", json!({"cancelId":id}), 0);
        assert!(cancel("reader").is_err());
        cancel("writer").unwrap().apply(&db, Decision::Once, 0).unwrap();
        assert!(reminders(&db, None).unwrap().is_empty());
        create().apply(&db, Decision::Once, 0).unwrap();
        assert_eq!(due(&db, 119_999).unwrap(), (vec![], Some(120_000)));
        init(&db).unwrap();
        assert_eq!(due(&db, 180_000).unwrap(), (vec![("writer".into(), "Check in".into())], None));
        assert_eq!(due(&db, 180_001).unwrap(), (vec![], None));
        assert!(reminders(&db, None).unwrap()[0].delivered);
    }
}
