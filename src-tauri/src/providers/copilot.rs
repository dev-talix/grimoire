//! GitHub Copilot chat through OpenCode, on the GitHub account signed in there. Text only: the
//! OpenCode config turns every tool off, and each turn starts only after OpenCode confirms it.
use super::{EventTx, ModelOption, ProviderEvent, StderrTail};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const PROVIDER: &str = "github-copilot";
const PROMPT: &str = "You are a familiar in Grimoire, a Mac app, chatting with the person who set you up. \
    You have no tools: you can't read files, run commands, or browse. Reply in plain text or Markdown.";
pub const NOT_SIGNED_IN: &str = "Sign in to GitHub Copilot in Models & plans, then try again.";
const NOT_INSTALLED: &str = "Install OpenCode from opencode.ai and sign in to GitHub Copilot, then try again.";
const TOOLS_UNCONFIRMED: &str =
    "OpenCode didn't confirm that its tools are off, so Grimoire didn't send the message. Update OpenCode, then try again.";
const TOOL_REFUSED: &str = "GitHub Copilot tried to use a tool, so Grimoire stopped the reply.";

/// What OpenCode keeps from Grimoire's environment. API keys and tokens never reach it, so a turn
/// can only use the Copilot sign-in, never a key that bills separately.
const KEPT_VARS: &[&str] = &[
    "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE",
    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
    "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "no_proxy", "all_proxy",
    "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS",
];

/// Only Copilot loads, nothing runs on its own (titles, summaries, compaction, updates, sharing),
/// and every tool is off, for all agents and again for the one Grimoire runs.
pub fn config() -> String {
    let tools = json!({"*": false});
    let permission = json!({"*": "deny"});
    json!({
        "enabled_providers": [PROVIDER],
        "share": "disabled",
        "autoupdate": false,
        "snapshot": false,
        "lsp": false,
        "formatter": false,
        "mcp": {},
        "instructions": [],
        "compaction": {"auto": false, "prune": false},
        "tools": tools,
        "permission": permission,
        "agent": {
            "title": {"disable": true},
            "summary": {"disable": true},
            "compaction": {"disable": true},
            "grimoire": {"mode": "primary", "prompt": PROMPT, "tools": tools, "permission": permission},
        },
    })
    .to_string()
}

/// An empty folder to run in, so no project config or instructions load.
fn workdir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("grimoire-copilot");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn opencode(args: &[&str]) -> Result<Command, String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut cmd = Command::new("opencode");
    cmd.env_clear();
    for name in KEPT_VARS {
        if let Ok(value) = std::env::var(name) {
            cmd.env(name, value);
        }
    }
    // The OpenCode installer puts it in ~/.opencode/bin and adds that to .zshrc only.
    cmd.env("PATH", format!("{}:{home}/.opencode/bin", super::cli_path()))
        .env("OPENCODE_CONFIG_CONTENT", config())
        // Grimoire keeps the chat, so OpenCode saves no sessions.
        .env("OPENCODE_DB", ":memory:")
        .env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
        .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
        .env("NO_COLOR", "1")
        .args(args)
        .arg("--pure")
        .current_dir(workdir()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(cmd)
}

fn spawn_error(err: std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        NOT_INSTALLED.into()
    } else {
        format!("Could not start OpenCode: {err}")
    }
}

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub text: String,
}

/// Runs a short OpenCode command that sends nothing to a model.
pub async fn output(args: &[&str]) -> Result<Output, String> {
    let run = opencode(args)?.output();
    let out = tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .map_err(|_| "OpenCode didn't answer in time. Try again.".to_string())?
        .map_err(spawn_error)?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let text = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)).trim().to_string();
    Ok(Output { ok: out.status.success(), stdout, text })
}

fn explain(text: &str) -> String {
    if text.contains("Provider not found") || text.contains("No providers found") {
        return NOT_SIGNED_IN.into();
    }
    "OpenCode couldn't complete the request. Check your Copilot sign-in and model, then retry.".into()
}

/// A model id Grimoire passes to OpenCode. "Auto" models are refused: Copilot picks the model for them.
pub fn model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c))
        && !id.split(['-', '.', '_', ':']).any(|part| part.eq_ignore_ascii_case("auto"))
}

fn parse_models(text: &str) -> Vec<ModelOption> {
    let mut models: Vec<_> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("github-copilot/"))
        .filter(|id| model_id(id))
        .map(|id| ModelOption {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            efforts: vec![],
            default_effort: None,
            is_default: false,
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    models
}

pub async fn signed_in() -> Result<Option<bool>, String> {
    let out = output(&["auth", "list"]).await?;
    Ok(if out.ok { crate::status::parse_opencode_auth(&out.text) } else { None })
}

async fn require_subscription() -> Result<(), String> {
    match signed_in().await? {
        Some(true) => Ok(()),
        Some(false) => Err(NOT_SIGNED_IN.into()),
        None => Err("Couldn't verify your GitHub Copilot sign-in. Check OpenCode, then try again.".into()),
    }
}

pub async fn models() -> Result<Vec<ModelOption>, String> {
    require_subscription().await?;
    let out = output(&["models", PROVIDER]).await?;
    if !out.ok {
        return Err(explain(&out.text));
    }
    Ok(parse_models(&out.stdout))
}

/// Whether OpenCode's resolved agent has every tool off and denies every permission. After the
/// deny, OpenCode adds folder rules for its own tool output, which only matter to a tool.
pub fn tools_off(text: &str) -> bool {
    let Some(agent) = text.find('{').and_then(|start| serde_json::from_str::<Value>(&text[start..]).ok()) else {
        return false;
    };
    let tools = agent["tools"].as_object().is_some_and(|t| !t.is_empty() && t.values().all(|v| v.as_bool() == Some(false)));
    let rules = agent["permission"].as_array().map(Vec::as_slice).unwrap_or_default();
    let deny_all = rules.iter().rposition(|rule| rule["permission"] == "*" && rule["pattern"] == "*" && rule["action"] == "deny");
    tools && deny_all.is_some_and(|at| rules[at + 1..].iter().all(|rule| rule["permission"] == "external_directory"))
}

/// One message with the memory, the earlier turns, and the new prompt, since each turn is a new OpenCode session.
fn transcript(messages: &[Value]) -> String {
    let text = |m: &Value| m["content"].as_str().unwrap_or_default().to_string();
    let Some((last, earlier)) = messages.split_last() else { return String::new() };
    let mut parts = vec![];
    let mut turns = vec![];
    for message in earlier {
        match message["role"].as_str() {
            Some("system") => parts.push(text(message)),
            Some("assistant") => turns.push(format!("You: {}", text(message))),
            _ => turns.push(format!("User: {}", text(message))),
        }
    }
    if parts.is_empty() && turns.is_empty() {
        return text(last);
    }
    if !turns.is_empty() {
        parts.push(format!("Earlier in this chat:\n\n{}", turns.join("\n\n")));
    }
    parts.push(format!("Reply to the user's new message:\n\n{}", text(last)));
    parts.join("\n\n---\n\n")
}

fn error_text(error: &Value) -> String {
    let message = error["data"]["message"].as_str().or(error["name"].as_str()).unwrap_or("unknown error");
    if message.starts_with("Unexpected server error") {
        return "GitHub Copilot couldn't reply. Check that this model is on your Copilot plan, or choose another.".into();
    }
    format!("GitHub Copilot couldn't reply: {message}")
}

/// Reads OpenCode's JSON events. Ok(true) when a reply came, and no tool call or error.
async fn read_events(stream: impl tokio::io::AsyncBufRead + Unpin, tx: &EventTx) -> Result<bool, String> {
    let mut lines = stream.lines();
    let mut answered = false;
    let (mut input, mut output) = (0, 0);
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
        let part = &event["part"];
        match event["type"].as_str() {
            Some("text") => {
                if let Some(text) = part["text"].as_str() {
                    answered |= !text.trim().is_empty();
                    let _ = tx.send(ProviderEvent::Delta(text.into()));
                }
            }
            Some("tool_use") => return Err(TOOL_REFUSED.into()),
            Some("step_finish") => {
                if part["reason"] == "tool-calls" {
                    return Err(TOOL_REFUSED.into());
                }
                let tokens = &part["tokens"];
                let count = |v: &Value| v.as_u64().unwrap_or(0);
                input += count(&tokens["input"]) + count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]);
                output += count(&tokens["output"]) + count(&tokens["reasoning"]);
                let _ = tx.send(ProviderEvent::Usage { input, output });
            }
            Some("error") => return Err(error_text(&event["error"])),
            _ => {}
        }
    }
    Ok(answered)
}

pub async fn reply(model: &str, messages: Vec<Value>, tx: &EventTx) -> Result<(), String> {
    if !model_id(model) {
        return Err("Choose a GitHub Copilot model.".into());
    }
    let (subscription, result) = tokio::join!(require_subscription(), output(&["debug", "agent", "grimoire"]));
    subscription?;
    let check = result?;
    if !check.ok {
        return Err(explain(&check.text));
    }
    if !tools_off(&check.stdout) {
        return Err(TOOLS_UNCONFIRMED.into());
    }
    let target = format!("{PROVIDER}/{model}");
    let mut child = opencode(&["run", "--format", "json", "--agent", "grimoire", "--title", "Grimoire", "--model", &target])?
        .stdin(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    // The prompt goes on stdin, so it never shows in the process list.
    let mut stdin = child.stdin.take().ok_or("OpenCode has no input.")?;
    stdin.write_all(transcript(&messages).as_bytes()).await.map_err(|e| e.to_string())?;
    drop(stdin);
    let stderr = StderrTail::default();
    if let Some(err) = child.stderr.take() {
        stderr.collect(err);
    }
    let _ = tx.send(ProviderEvent::Model(model.into()));
    let stdout = child.stdout.take().ok_or("OpenCode has no output.")?;
    let answered = read_events(BufReader::new(stdout), tx).await?;
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(explain(&stderr.final_text().await));
    }
    if !answered {
        return Err("GitHub Copilot didn't finish the reply. Try again.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_named_copilot_models_only() {
        let list = parse_models("github-copilot/gpt-5.4-nano\ngithub-copilot/auto\ngithub-copilot/copilot-auto\nopencode/big-pickle\ngithub-copilot/claude-sonnet-4.5\ngithub-copilot/bad id\n");
        let ids: Vec<_> = list.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["claude-sonnet-4.5", "gpt-5.4-nano"]);
        assert!(!model_id("") && !model_id("gpt/../x") && !model_id("Auto"));
    }

    #[test]
    fn config_turns_tools_off_and_loads_only_copilot() {
        let config: Value = serde_json::from_str(&config()).unwrap();
        assert_eq!(config["enabled_providers"], json!(["github-copilot"]));
        assert_eq!(config["tools"], json!({"*": false}));
        assert_eq!(config["agent"]["grimoire"]["permission"], json!({"*": "deny"}));
        assert_eq!(config["agent"]["title"]["disable"], true);
        assert_eq!(config["share"], "disabled");
    }

    #[test]
    fn runs_only_when_opencode_confirms_tools_are_off() {
        let deny = r#"{"permission":"*","action":"deny","pattern":"*"}"#;
        let allow = r#"{"permission":"*","action":"allow","pattern":"*"}"#;
        let folder = r#"{"permission":"external_directory","pattern":"/x/tool-output/*","action":"allow"}"#;
        let read = r#"{"permission":"read","pattern":"*","action":"allow"}"#;
        let agent = |tools: &str, last: &str| format!(r#"{{"name":"grimoire","tools":{tools},"permission":[{allow},{last}]}}"#);
        assert!(tools_off(&agent(r#"{"bash":false,"read":false}"#, deny)));
        assert!(tools_off(&agent(r#"{"bash":false}"#, &format!("{deny},{folder}"))));
        assert!(!tools_off(&agent(r#"{"bash":false}"#, &format!("{deny},{read}"))));
        assert!(!tools_off(&agent(r#"{"bash":false,"read":true}"#, deny)));
        assert!(!tools_off(&agent(r#"{"bash":false}"#, allow)));
        assert!(!tools_off(&agent("{}", deny)));
        // What OpenCode 1.18.30 printed for this config.
        assert!(tools_off(include_str!("../testdata/opencode-agent.json")));
        assert!(!tools_off("Error: No providers found"));
    }

    #[test]
    fn sends_memory_and_history_in_one_message() {
        let only = transcript(&[json!({"role":"user","content":"Hi"})]);
        assert_eq!(only, "Hi");
        let full = transcript(&[
            json!({"role":"system","content":"Grimoire memory: likes tea"}),
            json!({"role":"user","content":"Hi"}),
            json!({"role":"assistant","content":"Hello"}),
            json!({"role":"user","content":"And now?"}),
        ]);
        assert!(full.starts_with("Grimoire memory: likes tea\n\n---\n\nEarlier in this chat:\n\nUser: Hi\n\nYou: Hello"));
        assert!(full.ends_with("Reply to the user's new message:\n\nAnd now?"));
    }

    #[tokio::test]
    async fn streams_text_and_usage_but_refuses_tools_and_errors() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let text = r#"{"type":"text","part":{"type":"text","text":"Hi"}}"#;
        let finish = r#"{"type":"step_finish","part":{"reason":"stop","tokens":{"input":5,"output":2,"reasoning":1,"cache":{"read":3,"write":0}}}}"#;
        let stream = format!("{{\"type\":\"step_start\"}}\n{text}\n{finish}\n");
        assert_eq!(read_events(stream.as_bytes(), &tx).await, Ok(true));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Delta("Hi".into()));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Usage { input: 8, output: 3 });
        assert_eq!(read_events(finish.as_bytes(), &tx).await, Ok(false));

        let tool = r#"{"type":"tool_use","part":{"tool":"bash"}}"#;
        let calls = r#"{"type":"step_finish","part":{"reason":"tool-calls"}}"#;
        for refused in [tool, calls] {
            assert_eq!(read_events(refused.as_bytes(), &tx).await, Err(TOOL_REFUSED.into()));
        }
        let error = r#"{"type":"error","error":{"name":"APIError","data":{"message":"quota exceeded"}}}"#;
        assert_eq!(read_events(error.as_bytes(), &tx).await, Err("GitHub Copilot couldn't reply: quota exceeded".into()));
    }

    #[test]
    fn says_to_sign_in_when_copilot_is_missing() {
        assert_eq!(explain("Error: Provider not found: github-copilot"), NOT_SIGNED_IN);
        assert_eq!(explain("Error: No providers found"), NOT_SIGNED_IN);
        assert!(!explain("boom\n\nprivate detail\n").contains("private detail"));
    }
}
