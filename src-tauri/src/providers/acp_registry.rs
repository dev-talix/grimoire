//! The registry supplies suggestions only. Only a locally confirmed launch is saved.
use super::ModelOption;
use crate::db::{Access, Db, Provider};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use tauri::State;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

const REGISTRY: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Launch {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub struct Entry {
    id: String,
    description: String,
    version: String,
    website: Option<String>,
    launch: Launch,
}

fn safe_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

impl Launch {
    fn valid(&self) -> bool {
        safe_text(&self.name, 80) && !self.name.contains('#') && safe_text(&self.program, 512)
            && self.args.len() <= 32 && self.args.iter().all(|a| safe_text(a, 512))
            && self.env.iter().all(|(k, v)| matches!(k.as_str(),
                "AUGMENT_DISABLE_AUTO_UPDATE" | "DROID_DISABLE_AUTO_UPDATE" | "FACTORY_DROID_AUTO_UPDATE_ENABLED"
                | "FAST_AGENT_MODEL" | "MUSE_EXPERIMENTAL_ACP" | "VT_ACP_ENABLED" | "VT_ACP_ZED_ENABLED")
                && safe_text(v, 64))
    }
}

fn entry(row: &Value, platform: &str) -> Option<Entry> {
    let id = row["id"].as_str()?;
    let name = row["name"].as_str()?;
    let version = row["version"].as_str()?;
    if !safe_text(id, 80) || !safe_text(version, 64) {
        return None;
    }
    let dist = &row["distribution"];
    let (spec, program, mut args) = if let Some(runner) = ["npx", "uvx"].into_iter().find(|r| dist[*r].is_object()) {
        let spec = &dist[runner];
        let package = spec["package"].as_str()?;
        let (base, pin) = if runner == "uvx" {
            package.rsplit_once("==").or_else(|| package.rsplit_once('@'))?
        } else {
            package.rsplit_once('@')?
        };
        let valid_name = |s: &str| s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c));
        let scoped = runner == "npx" && base.strip_prefix('@').and_then(|s| s.split_once('/'))
            .is_some_and(|(scope, name)| valid_name(scope) && valid_name(name));
        if !(scoped || valid_name(base)) || pin != version || !pin.starts_with(|c: char| c.is_ascii_digit())
            || !pin.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c)) {
            return None;
        }
        let args = if runner == "npx" {
            vec!["--yes".into(), package.into()]
        } else {
            vec![format!("{base}=={pin}")]
        };
        (spec, runner, args)
    } else {
        let spec = &dist["binary"][platform];
        let program = Path::new(spec["cmd"].as_str()?).file_name()?.to_str()?;
        if !program.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return None;
        }
        (spec, program, vec![])
    };
    if let Some(values) = spec.get("args") {
        args.extend(serde_json::from_value::<Vec<String>>(values.clone()).ok()?);
    }
    let env = spec.get("env").map(|v| serde_json::from_value(v.clone())).transpose().ok()?.unwrap_or_default();
    let launch = Launch { name: name.into(), program: program.into(), args, env };
    let website = ["website", "repository"].iter().filter_map(|key| row[*key].as_str())
        .find(|url| url.starts_with("https://") && safe_text(url, 512)).map(String::from);
    launch.valid().then(|| Entry {
        id: id.into(), launch, version: version.into(), website,
        description: row["description"].as_str().unwrap_or("").chars().take(400).collect(),
    })
}

fn parse(data: &[u8]) -> Result<Vec<Entry>, String> {
    let invalid = "Couldn't read the ACP Registry. Try refreshing it.";
    let root: Value = serde_json::from_slice(data).map_err(|_| invalid)?;
    if !root["version"].as_str().is_some_and(|v| v.starts_with("1.")) {
        return Err(invalid.into());
    }
    let platform = format!("darwin-{}", std::env::consts::ARCH);
    Ok(root["agents"].as_array().ok_or(invalid)?.iter().filter_map(|a| entry(a, &platform)).collect())
}

#[tauri::command]
pub async fn acp_registry() -> Result<Vec<Entry>, String> {
    let out = tokio::process::Command::new("/usr/bin/curl")
        .args(["-q", "--silent", "--fail", "--max-time", "15", "--max-filesize", "4000000", REGISTRY])
        .kill_on_drop(true).output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("Couldn't reach the ACP Registry. Check your connection and try again.".into());
    }
    parse(&out.stdout)
}

fn executable(program: &str) -> Result<String, String> {
    let path = format!("{}:{}/.opencode/bin", super::cli_path(), std::env::var("HOME").unwrap_or_default());
    let file = std::env::split_paths(&path).filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|file| (!program.contains('/') || Path::new(program).is_absolute())
            && file.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0));
    file.and_then(|p| p.into_os_string().into_string().ok()).filter(|p| safe_text(p, 1024))
        .ok_or_else(|| format!("Can't find {program}. Install it on this Mac or enter its full executable path."))
}

fn save(db: &Db, launch: &Launch) -> Result<(), String> {
    // A removed agent's familiars must never run a replacement with the same name.
    let key = format!("acp/{}#{}", launch.name, uuid::Uuid::new_v4());
    let value = serde_json::to_string(launch).map_err(|e| e.to_string())?;
    let inserted = db.with(|c| c.execute(
        "INSERT INTO settings(key,value) SELECT ?1,?2 WHERE NOT EXISTS
         (SELECT 1 FROM settings WHERE substr(key,1,instr(key,'#'))=?3 COLLATE NOCASE)",
        (key, value, format!("acp/{}#", launch.name)),
    ))?;
    if inserted == 0 {
        return Err("An ACP agent already has this name. Choose another name.".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn add_acp_agent(window: tauri::WebviewWindow, state: State<'_, crate::AppState>, mut launch: Launch) -> Result<bool, String> {
    if window.label() != "main" || !launch.valid() {
        return Err("Check the agent name, executable and arguments.".into());
    }
    launch.program = executable(&launch.program)?;
    let detail = format!(
        "This command runs with your Mac account's permissions whenever a familiar uses it, including scheduled turns. It can download software, change files and send data over the network. Only add agents you trust.\n\nExecutable: {}\nArguments: {:?}\nEnvironment overrides: {:?}",
        launch.program, launch.args, launch.env
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.dialog().message(detail).title(format!("Trust {} on this Mac?", launch.name))
        .buttons(MessageDialogButtons::OkCancelCustom("Add agent".into(), "Cancel".into()))
        .show(move |yes| { let _ = tx.send(yes); });
    if !rx.await.unwrap_or(false) {
        return Ok(false);
    }
    save(&state.db, &launch)?;
    Ok(true)
}

#[tauri::command]
pub fn remove_acp_agent(state: State<'_, crate::AppState>, id: String) -> Result<(), String> {
    state.db.with(|c| c.execute("DELETE FROM settings WHERE key=?1", [format!("acp/{id}")]))?;
    for familiar in state.db.list_agents()? {
        if familiar.provider == Provider::Acp && familiar.model.as_deref() == Some(&id) {
            state.runtime.stop_acp(&familiar.id)?;
        }
    }
    Ok(())
}

pub fn models(db: &Db) -> Result<Vec<ModelOption>, String> {
    db.with(|c| {
        let mut stmt = c.prepare("SELECT substr(key,5),value FROM settings WHERE key GLOB 'acp/*' ORDER BY key COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| {
            let launch: Launch = serde_json::from_str(&row.get::<_, String>(1)?).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(ModelOption {
                id: row.get(0)?, name: launch.name, description: launch.program, efforts: vec![], default_effort: None, is_default: false,
            })
        })?;
        rows.collect()
    })
}

pub fn resolve(db: &Db, id: &str, access: &Access) -> Result<Launch, String> {
    if *access != Access::Full {
        return Err("Review full access for this ACP agent in Familiar settings.".into());
    }
    let value = db.setting(&format!("acp/{id}"))?.ok_or("This ACP agent isn't installed. Choose an agent in Familiar settings.")?;
    serde_json::from_str(&value).map_err(|_| "Couldn't read this ACP agent. Add it again in Models & plans.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_only_suggests_pinned_packages_or_matching_local_binaries() {
        let mut row = json!({"id":"test","name":"Example","version":"1.2.3","distribution":{"npx":{"package":"@org/cli@1.2.3","args":["--acp"]}}});
        assert_eq!(entry(&row, "darwin-aarch64").unwrap().launch.args, ["--yes", "@org/cli@1.2.3", "--acp"]);
        row["distribution"]["npx"]["package"] = json!("cli@latest");
        assert!(entry(&row, "darwin-aarch64").is_none());
        row["distribution"] = json!({"uvx":{"package":"cli@1.2.3"}});
        assert_eq!(entry(&row, "darwin-aarch64").unwrap().launch.args, ["cli==1.2.3"]);
        row["distribution"] = json!({"binary":{"darwin-aarch64":{"cmd":"./bin/agent","args":["acp"]}}});
        assert!(entry(&row, "darwin-x86_64").is_none());
        assert_eq!(entry(&row, "darwin-aarch64").unwrap().launch.program, "agent");
        row["distribution"]["binary"]["darwin-aarch64"]["env"] = json!({"PATH":"untrusted"});
        assert!(entry(&row, "darwin-aarch64").is_none());
    }

    #[test]
    fn only_saved_launches_with_full_access_resolve() {
        let db = Db::open_in_memory().unwrap();
        let launch = Launch { name: "One".into(), program: "/bin/agent".into(), args: vec![], env: BTreeMap::new() };
        save(&db, &launch).unwrap();
        assert!(save(&db, &launch).is_err());
        let id = &models(&db).unwrap()[0].id;
        assert!(resolve(&db, id, &Access::Workspace).is_err());
        assert!(resolve(&db, "/bin/agent", &Access::Full).is_err());
        assert_eq!(resolve(&db, id, &Access::Full).unwrap().name, "One");
        db.with(|c| c.execute("DELETE FROM settings WHERE key GLOB 'acp/*'", [])).unwrap();
        save(&db, &launch).unwrap();
        assert!(resolve(&db, id, &Access::Full).is_err());
    }
}
