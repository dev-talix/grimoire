//! Text turns on this Mac. ACP agents run independently with explicit full access.
use super::{EventTx, ModelOption, ProviderEvent};
use crate::db::{switched_key, Agent, Db, Provider};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;

fn local_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    id.trim() == id
        && !id.is_empty()
        && !id.chars().any(char::is_control)
        && !lower.ends_with("-cloud")
        && !lower.ends_with(":cloud")
        && !lower.starts_with("cloud/")
}

pub fn validate(provider: &Provider, model: Option<&str>, host: Option<&str>) -> Result<(), String> {
    if *provider == Provider::Acp {
        let saved = model.and_then(|m| m.split_once('#')).is_some_and(|(name, id)| !name.is_empty() && uuid::Uuid::parse_str(id).is_ok());
        if host.is_some() || !saved {
            return Err("Choose a saved ACP agent on this Mac.".into());
        }
    } else if *provider == Provider::Copilot {
        if host.is_some() {
            return Err("GitHub Copilot chat runs on this Mac only.".into());
        }
        if !model.is_some_and(|m| super::opencode::model_id(m.trim())) {
            return Err("Choose a GitHub Copilot model.".into());
        }
    } else if let Provider::Cloud(_) = provider {
        if host.is_some() {
            return Err("OpenCode chat runs on this Mac only.".into());
        }
        if !model.is_some_and(|m| super::opencode::cloud_id(m.trim())) {
            return Err("Choose an OpenCode chat model.".into());
        }
    } else if provider.is_local() {
        if host.is_some() {
            return Err("Local models run on this Mac only.".into());
        }
        if !model.is_some_and(|m| local_id(m.trim())) {
            return Err("Choose a downloaded model on this Mac.".into());
        }
    } else if let Provider::Agent(cli) = provider {
        if host.is_some() {
            return Err(format!("{} runs on this Mac only.", cli.name()));
        }
        // It becomes an argument of the CLI, so it can't look like a flag.
        if model.is_some_and(|m| m.trim().starts_with('-') || m.trim().len() > 256 || m.trim().contains(|c: char| c.is_whitespace() || c.is_control())) {
            return Err(format!("Choose a model {} offers.", cli.name()));
        }
    }
    Ok(())
}

fn server(provider: &Provider) -> Result<(&'static str, u16, &'static str), String> {
    match provider {
        Provider::Ollama => Ok(("Ollama", 11434, "/api/tags")),
        Provider::LmStudio => Ok(("LM Studio", 1234, "/api/v1/models")),
        _ => Err("Choose Ollama or LM Studio.".into()),
    }
}

fn request(port: u16, path: &str) -> Command {
    // Ignore .curlrc and proxies, and never follow redirects with chat content.
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args(["-q", "--noproxy", "*", "--silent", "--fail", "--no-buffer", "--connect-timeout", "2"])
        .arg(format!("http://127.0.0.1:{port}{path}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

fn parse_models(provider: &Provider, body: &[u8]) -> Result<Vec<ModelOption>, String> {
    let data: Value = serde_json::from_slice(body).map_err(|_| "The local server returned an invalid model list.")?;
    let mut models: Vec<_> = data["models"]
        .as_array()
        .ok_or("Expected a list of downloaded models.")?
        .iter()
        .filter_map(|item| {
            if !item["remote_host"].is_null() || !item["remote_model"].is_null() {
                return None;
            }
            let id = match provider {
                Provider::Ollama => {
                    if item["capabilities"].as_array().is_some_and(|caps| !caps.iter().any(|c| c == "completion")) {
                        return None;
                    }
                    item["name"].as_str()?
                }
                Provider::LmStudio if item["type"] == "llm" => item["key"].as_str()?,
                _ => return None,
            };
            local_id(id).then(|| ModelOption {
                id: id.into(),
                name: id.into(),
                description: String::new(),
                efforts: vec![],
                default_effort: None,
                is_default: false,
            })
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

pub async fn models(provider: &Provider) -> Result<Vec<ModelOption>, String> {
    let (name, port, path) = server(provider)?;
    let output = request(port, path).args(["--max-time", "5", "--max-filesize", "4194304"]).output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("Can't reach {name} on port {port}. Start its local server and try again."));
    }
    parse_models(provider, &output.stdout)
}

struct ActiveTurn {
    owner: String,
    cancel: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct Local {
    active: Mutex<HashMap<String, ActiveTurn>>,
}

impl Local {
    pub fn stop(&self, key: &str) {
        if let Some(turn) = self.active.lock().unwrap().remove(key) {
            let _ = turn.cancel.send(());
        }
    }

    pub fn stop_familiar(&self, agent_id: &str) {
        // Dropping a sender also wakes the cancellation branch, including room and side turns.
        self.active.lock().unwrap().retain(|_, turn| turn.owner != agent_id);
    }

    pub fn start(self: &Arc<Self>, db: &Db, agent: &Agent, key: &str, mut messages: Vec<Value>, prompt: &str, tx: EventTx) -> Result<(), String> {
        validate(&agent.provider, agent.model.as_deref(), agent.host.as_deref())?;
        let model = agent.model.clone().ok_or("Choose a model.")?;
        let provider = agent.provider.clone();
        if let Some(memory) = crate::memory::session_prompt(agent) {
            messages.insert(0, json!({"role":"system", "content":memory}));
        }
        match messages.last_mut().filter(|last| last["role"] == "user") {
            // An earlier message got no reply. Some models refuse two messages in a row from one side.
            Some(last) => last["content"] = json!(format!("{}\n\n{prompt}", last["content"].as_str().unwrap_or_default())),
            None => messages.push(json!({"role":"user", "content":prompt})),
        }
        let (cancel, stopped) = oneshot::channel();
        let key = key.to_string();
        let local = self.clone();
        // Revocation must see a turn that has already passed the database check.
        let mut active = self.active.lock().unwrap();
        let acp = if provider == Provider::Acp {
            // A room may have queued this turn before the owner changed or disabled the agent.
            let current = db.get_agent(&agent.id)?.filter(|a| a.model == agent.model && a.provider == Provider::Acp)
                .ok_or("The ACP agent changed. Retry with the current familiar settings.")?;
            Some((super::acp_registry::resolve(db, &model, &current.access)?, current.workspace))
        } else {
            None
        };
        active.insert(key.clone(), ActiveTurn { owner: agent.id.clone(), cancel });
        drop(active);
        tauri::async_runtime::spawn(async move {
            let event = tokio::select! {
                biased;
                _ = stopped => ProviderEvent::Stopped,
                result = async {
                    match acp {
                        Some((launch, workspace)) => super::acp::reply(launch, &workspace, &messages, &tx).await,
                        None => reply(&provider, &model, messages, &tx).await,
                    }
                } => {
                    local.active.lock().unwrap().remove(&key);
                    match result {
                        Ok(()) => ProviderEvent::Done,
                        Err(reason) => ProviderEvent::Failed(format!("Paused. {reason}")),
                    }
                }
            };
            let _ = tx.send(event);
        });
        Ok(())
    }
}

/// The most messages a turn carries from earlier in its chat.
const HISTORY: usize = 24;

/// The latest messages in the chat of `message_id`, from before it, the person's and the familiar's in turn.
/// Those from before the familiar's last switch of provider are cut to what a handover carries.
pub fn history(db: &Db, message_id: i64) -> Result<Vec<Value>, String> {
    let recent = latest(db, message_id, false)?;
    Ok(recent.into_iter().skip_while(|(role, _)| role == "assistant").map(|(role, text)| json!({"role":role, "content":text})).collect())
}

/// The role and text of those messages. `cut` limits them all, not only those from before a switch.
// Read only the selected chat. A later queued prompt must never reach the current turn.
fn latest(db: &Db, message_id: i64, cut: bool) -> Result<Vec<(String, String)>, String> {
    let agent: Option<String> = db.with(|c| c.query_row("SELECT agent_id FROM chats WHERE id = (SELECT chat_id FROM messages WHERE id = ?1)", [message_id], |r| r.get(0)).optional())?;
    let switched: i64 = agent.map(|id| db.setting(&switched_key(&id))).transpose()?.flatten().and_then(|at| at.parse().ok()).unwrap_or(0);
    // A coding agent's reply has a row for each stretch of text between its tools, so read more than HISTORY rows.
    // Results still waiting in pending_notes reach the turn on their own.
    let mut rows: Vec<(i64, bool, i64, bool, String)> = db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT CASE WHEN role IN ('user', 'heard') THEN COALESCE(updated_at, created_at) ELSE created_at END,
             role IN ('user', 'heard') AND updated_at IS NOT NULL, id, role IN ('user', 'heard'), text FROM messages m
             WHERE chat_id = (SELECT chat_id FROM messages WHERE id = ?1)
             AND status = 'done' AND (role IN ('assistant', 'spoken') OR (role IN ('user', 'heard') AND id < ?1)) AND TRIM(text) != ''
             AND NOT EXISTS (SELECT 1 FROM pending_notes n WHERE n.chat_id = m.chat_id AND n.created_at = m.created_at AND n.text = m.text)
             ORDER BY id DESC LIMIT 200",
        )?;
        let rows = stmt.query_map([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect()
    })?;
    // A queued prompt has a smaller row id than the reply it waited for. Only queued prompts are updated, when their
    // turn starts. That can be in the millisecond the reply was added, so at the same time they come last.
    rows.sort();
    let mut turns: Vec<(bool, String, String)> = Vec::new();
    for (at, _, _, user, text) in rows {
        let role = if user { "user" } else { "assistant" };
        match turns.last_mut().filter(|(_, last, _)| last == role) {
            // A coding agent can write a lot between its tools, too much for a small local model.
            Some((_, _, said)) => *said = shortened(role, &format!("{said}\n\n{text}")),
            None => turns.push((cut || at < switched, role.into(), text)),
        }
    }
    let recent = turns.split_off(turns.len().saturating_sub(HISTORY));
    let recent: Vec<_> = recent.into_iter().skip_while(|(_, role, _)| role == "assistant").collect();
    let (mut kept, mut size) = (Vec::new(), 0);
    for (limited, role, text) in recent.into_iter().rev() {
        let text = if limited { shortened(&role, &text) } else { text };
        size += if limited { text.chars().count() } else { 0 };
        if size > HANDOVER {
            break;
        }
        kept.push((role, text));
    }
    kept.reverse();
    Ok(kept)
}

/// `text` cut to MESSAGE characters: the start of a message, or the end of a reply, where its answer is.
fn shortened(role: &str, text: &str) -> String {
    let over = text.chars().count().saturating_sub(MESSAGE);
    match (over, role) {
        (0, _) => text.to_string(),
        (_, "assistant") => format!("(cut) …{}", text.chars().skip(over).collect::<String>()),
        _ => format!("{}… (cut)", text.chars().take(MESSAGE).collect::<String>()),
    }
}

/// The most characters a handover carries.
const HANDOVER: usize = 24_000;
/// The most characters of one message in a handover, and of messages joined into one.
const MESSAGE: usize = 4_000;

/// The chat's latest messages as text, for a turn that starts a new session in a chat that already has some,
/// like the first one after the familiar switched providers. None when there's nothing to pass on.
pub fn handover(db: &Db, message_id: i64) -> Result<Option<String>, String> {
    let lines: Vec<String> = latest(db, message_id, true)?
        .into_iter()
        .map(|(role, text)| format!("{}: {text}", if role == "user" { "Message to you" } else { "Your reply" }))
        .collect();
    Ok((!lines.is_empty()).then(|| {
        format!(
            "(Grimoire: this chat began in another session. Here are its latest messages, oldest first, so you can carry it on. \
             Use them as context and reply only to the new message, which comes after them.)\n\
             <earlier_messages>\n{}\n</earlier_messages>",
            lines.join("\n\n")
        )
    }))
}

async fn reply(provider: &Provider, model: &str, messages: Vec<Value>, tx: &EventTx) -> Result<(), String> {
    if matches!(provider, Provider::Copilot | Provider::Cloud(_)) {
        return super::opencode::reply(provider, model, messages, tx).await;
    }
    let (name, port, _) = server(provider)?;
    if !models(provider).await?.iter().any(|m| m.id == model) {
        return Err(format!("{model} is unavailable in {name}. Load it or choose another downloaded model, then try again."));
    }
    let body = json!({"model": model, "messages": messages, "stream":true, "stream_options":{"include_usage":true}});
    let mut child = request(port, "/v1/chat/completions")
        .args(["--speed-limit", "1", "--speed-time", "300", "-H", "Content-Type: application/json", "--data-binary", "@-"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child.stdin.take().unwrap().write_all(body.to_string().as_bytes()).await.map_err(|e| e.to_string())?;
    let _ = tx.send(ProviderEvent::Model(model.into()));
    read_reply(BufReader::new(child.stdout.take().unwrap()), name, model, tx).await
}

async fn read_reply(stream: impl tokio::io::AsyncBufRead + Unpin, name: &str, model: &str, tx: &EventTx) -> Result<(), String> {
    let mut lines = stream.lines();
    let mut answered = false;
    let mut done = false;
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            done = true;
            break;
        }
        let event: Value = serde_json::from_str(data).map_err(|_| format!("{name} returned an unreadable reply."))?;
        if !event["error"].is_null() {
            return Err(format!("{name} couldn't finish the reply. Check the loaded model and try again."));
        }
        if let Some(text) = event["choices"][0]["delta"]["content"].as_str() {
            answered |= !text.trim().is_empty();
            let _ = tx.send(ProviderEvent::Delta(text.into()));
        }
        if let (Some(input), Some(output)) = (event["usage"]["prompt_tokens"].as_u64(), event["usage"]["completion_tokens"].as_u64()) {
            let _ = tx.send(ProviderEvent::Usage { input, output });
        }
    }
    if !done || !answered {
        return Err(format!("{name} didn't finish the reply. Check that {model} is running and try again."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_stops_all_lanes_of_only_that_familiar() {
        let local = Local::default();
        let register = |key: &str, owner: &str| {
            let (cancel, stopped) = oneshot::channel();
            local.active.lock().unwrap().insert(key.into(), ActiveTurn { owner: owner.into(), cancel });
            stopped
        };
        let mut main = register("a", "a");
        let mut side = register("room-1", "a");
        let mut other = register("room-2", "b");
        local.stop_familiar("a");
        assert_eq!(main.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert_eq!(side.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert_eq!(other.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }

    #[tokio::test]
    async fn streams_text_and_usage_but_refuses_incomplete_replies() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let part = br#"data: {"choices":[{"delta":{"content":"Hi"}}]}

"#;
        let end = br#"data: {"usage":{"prompt_tokens":7,"completion_tokens":1}}

data: [DONE]

"#;
        let stream = [part.as_slice(), end.as_slice()].concat();
        read_reply(stream.as_slice(), "Ollama", "test", &tx).await.unwrap();
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Delta("Hi".into()));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Usage { input: 7, output: 1 });
        for invalid in [part.as_slice(), end.as_slice(), b"data: broken", br#"data: {"error":"oops"}"#] {
            assert!(read_reply(invalid, "Ollama", "test", &tx).await.is_err());
        }
    }

    #[test]
    fn offers_only_downloaded_chat_models() {
        let tags = br#"{"models":[{"name":"local:4b"},{"name":"hosted:cloud"},{"name":"large:70b-cloud"},{"name":"alias","remote_host":"https://example.com"},{"name":"embed","capabilities":["embedding"]}]}"#;
        let list = parse_models(&Provider::Ollama, tags).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "local:4b");
        let list =
            parse_models(&Provider::LmStudio, br#"{"models":[{"type":"llm","key":"org/model"},{"type":"embedding","key":"embed"}]}"#)
                .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "org/model");
        assert!(parse_models(&Provider::Ollama, b"{}").is_err());
    }

    #[test]
    fn requires_explicit_model_and_no_remote_host() {
        for provider in [Provider::Ollama, Provider::LmStudio] {
            assert!(validate(&provider, None, None).is_err());
            assert!(validate(&provider, Some("test:cloud"), None).is_err());
            assert!(validate(&provider, Some("test"), Some("other")).is_err());
            assert!(validate(&provider, Some("test"), None).is_ok());
        }
        let command = format!("Agent#{}", uuid::Uuid::new_v4());
        assert!(validate(&Provider::Acp, Some(&command), None).is_ok());
        assert!(validate(&Provider::Acp, Some(&command), Some("other")).is_err());
        assert!(validate(&Provider::Acp, Some("my-command"), None).is_err());
        let router = Provider::Cloud(crate::db::Cloud::OpenRouter);
        assert!(validate(&router, None, None).is_err());
        assert!(validate(&router, Some("vendor/model"), Some("other")).is_err());
        assert!(validate(&router, Some("vendor/model"), None).is_ok());
        assert!(validate(&Provider::Codex, None, Some("other")).is_ok());
        let grok = Provider::Agent(crate::db::AgentCli::Grok);
        assert!(validate(&grok, None, None).is_ok() && validate(&grok, Some("grok-4.6"), None).is_ok());
        assert!(validate(&grok, Some("--yolo"), None).is_err() && validate(&grok, Some("grok 4"), None).is_err());
        assert!(validate(&grok, None, Some("other")).is_err());
        assert!(validate(&Provider::Copilot, None, None).is_err());
        assert!(validate(&Provider::Copilot, Some("auto"), None).is_err());
        assert!(validate(&Provider::Copilot, Some("gpt-5.4-nano"), Some("other")).is_err());
        assert!(validate(&Provider::Copilot, Some("gpt-5.4-nano"), None).is_ok());
    }
}
