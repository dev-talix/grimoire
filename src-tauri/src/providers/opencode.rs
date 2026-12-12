//! Text chat through OpenCode. Only Copilot requires a GitHub subscription.
use super::{EventTx, ModelOption, ProviderEvent, StderrTail};
use crate::db::{Cloud, Provider};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

pub const COPILOT: &str = "github-copilot";
const PROMPT: &str = "You are a familiar in Grimoire, a Mac app, chatting with the person who set you up. \
    You have no tools: you can't read files, run commands, or browse. Reply in plain text or Markdown.";
pub const NOT_SIGNED_IN: &str = "Sign in to GitHub Copilot in Models & plans, then try again.";
const NOT_INSTALLED: &str = "Install OpenCode from opencode.ai, then try again.";
const TOOLS_UNCONFIRMED: &str =
    "OpenCode didn't confirm that its tools are off, so Grimoire didn't send the message. Update OpenCode, then try again.";
const TOOL_REFUSED: &str = "OpenCode tried to use a tool, so Grimoire stopped the reply.";

/// Use credentials saved in OpenCode, never API keys inherited from Grimoire.
pub(super) const KEPT_VARS: &[&str] = &[
    "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE",
    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
    "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "no_proxy", "all_proxy",
    "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS",
];

/// Nothing runs on its own (titles, summaries, compaction, updates, sharing),
/// and every tool is off, for all agents and again for the one Grimoire runs.
fn config(providers: &[&str]) -> String {
    let tools = json!({"*": false});
    let permission = json!({"*": "deny"});
    json!({
        "enabled_providers": providers,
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

fn opencode(providers: &[&str], args: &[&str]) -> Result<Command, String> {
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
        .env("OPENCODE_CONFIG_CONTENT", config(providers))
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

// OpenCode 1.18 can truncate model and agent details to a pipe. Unlink the file before it gets any data.
fn output_file() -> std::io::Result<std::fs::File> {
    let path = std::env::temp_dir().join(format!("grimoire-models-{}", uuid::Uuid::new_v4()));
    let file = std::fs::File::create_new(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

/// Runs a short OpenCode command that sends nothing to a model.
pub async fn output(providers: &[&str], args: &[&str]) -> Result<Output, String> {
    use std::io::{Read, Seek};
    let mut file = output_file().map_err(|e| e.to_string())?;
    let run = opencode(providers, args)?
        .stdout(file.try_clone().map_err(|e| e.to_string())?)
        .spawn()
        .map_err(spawn_error)?
        .wait_with_output();
    let out = tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .map_err(|_| "OpenCode didn't answer in time. Try again.".to_string())?
        .map_err(spawn_error)?;
    let mut stdout = String::new();
    file.rewind().and_then(|()| file.read_to_string(&mut stdout)).map_err(|e| e.to_string())?;
    let text = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)).trim().to_string();
    Ok(Output { ok: out.status.success(), stdout, text })
}

fn explain(provider: &str, text: &str) -> String {
    if provider != COPILOT {
        return "OpenCode couldn't complete the request. Check your provider and model in Models & plans.".into();
    }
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
    let out = output(&[COPILOT], &["auth", "list"]).await?;
    Ok(if out.ok { crate::status::parse_opencode_auth(&out.text) } else { None })
}

async fn require_subscription() -> Result<(), String> {
    match signed_in().await? {
        Some(true) => Ok(()),
        Some(false) => Err(NOT_SIGNED_IN.into()),
        None => Err("Couldn't verify your GitHub Copilot sign-in. Check OpenCode, then try again.".into()),
    }
}

pub async fn copilot_models() -> Result<Vec<ModelOption>, String> {
    require_subscription().await?;
    let out = output(&[COPILOT], &["models", COPILOT]).await?;
    if !out.ok {
        return Err(explain(COPILOT, &out.text));
    }
    Ok(parse_models(&out.stdout))
}

// OpenRouter and Groq use namespaced ids such as vendor/model:free.
pub fn cloud_id(id: &str) -> bool {
    id.len() <= 256 && id.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && part.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:~".contains(c))
            && !part.split(['-', '.', '_', ':']).any(|s| s.eq_ignore_ascii_case("auto"))
    })
}

// Each verbose entry is a provider/model line followed by one JSON object.
fn parse_catalog(mut text: &str, providers: &[&str]) -> Result<HashMap<String, Vec<ModelOption>>, String> {
    let mut catalog = HashMap::<String, Vec<ModelOption>>::new();
    let invalid = "Couldn't read OpenCode's model list. Update OpenCode and refresh.";
    while !text.trim().is_empty() {
        let (header, rest) = text.trim_start().split_once('\n').ok_or(invalid)?;
        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let model = stream.next().and_then(Result::ok).ok_or(invalid)?;
        text = &rest[stream.byte_offset()..];
        let (provider, id) = header.trim().split_once('/').ok_or(invalid)?;
        let caps = &model["capabilities"];
        if !providers.contains(&provider) || !cloud_id(id) || model["providerID"] != provider || model["id"] != id
            || caps["input"]["text"] != true || caps["output"]["text"] != true {
            continue;
        }
        let name = model["name"].as_str().unwrap_or(id);
        catalog.entry(provider.to_string()).or_default().push(ModelOption {
            id: id.into(),
            name: name.into(),
            description: if name == id { String::new() } else { id.into() },
            efforts: vec![],
            default_effort: None,
            is_default: false,
        });
    }
    Ok(catalog)
}

async fn catalog(providers: &[&str]) -> Result<HashMap<String, Vec<ModelOption>>, String> {
    let out = output(providers, &["models", "--verbose"]).await?;
    if !out.ok {
        return Err("Couldn't list OpenCode models. Check Models & plans.".into());
    }
    parse_catalog(&out.stdout, providers)
}

pub async fn models(service: Cloud) -> Result<Vec<ModelOption>, String> {
    Ok(catalog(&[service.id()]).await?.remove(service.id()).unwrap_or_default())
}

#[tauri::command]
pub async fn opencode_model_counts() -> Result<HashMap<String, usize>, String> {
    let all = catalog(&Cloud::ALL.map(Cloud::id)).await?;
    Ok(all.into_iter().map(|(id, models)| (id, models.len())).collect())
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
pub(super) fn transcript(messages: &[Value]) -> String {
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

fn error_text(provider: &str, error: &Value) -> String {
    if provider != COPILOT {
        // Provider messages can include request details. Report the cause without echoing them.
        return match error["data"]["statusCode"].as_u64() {
            Some(401 | 403) => "The provider denied access. Check your account and model in Models & plans.".into(),
            Some(402) => "The provider requires payment. Check your credits or billing settings.".into(),
            Some(429) => "The provider's usage limit was reached. Check your quota or try again later.".into(),
            Some(500..=599) => "The provider is unavailable. Try again later.".into(),
            _ => explain(provider, ""),
        };
    }
    let message = error["data"]["message"].as_str().or(error["name"].as_str()).unwrap_or("unknown error");
    if message.starts_with("Unexpected server error") {
        return "GitHub Copilot couldn't reply. Check that this model is on your Copilot plan, or choose another.".into();
    }
    format!("GitHub Copilot couldn't reply: {message}")
}

/// Reads OpenCode's JSON events. Ok(true) when a reply came, and no tool call or error.
async fn read_events(provider: &str, stream: impl tokio::io::AsyncBufRead + Unpin, tx: &EventTx) -> Result<bool, String> {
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
            Some("error") => return Err(error_text(provider, &event["error"])),
            _ => {}
        }
    }
    Ok(answered)
}

pub async fn reply(source: &Provider, model: &str, messages: Vec<Value>, tx: &EventTx) -> Result<(), String> {
    let provider = match source {
        Provider::Copilot if model_id(model) => COPILOT,
        Provider::Cloud(service) if cloud_id(model) => service.id(),
        _ => return Err("Choose an OpenCode chat model.".into()),
    };
    let verify = async {
        if let Provider::Cloud(service) = source {
            if !models(*service).await?.iter().any(|m| m.id == model) {
                return Err("OpenCode no longer lists this model. Check Models & plans or choose another model.".into());
            }
            Ok(())
        } else {
            require_subscription().await
        }
    };
    let enabled = [provider];
    let (available, result) = tokio::join!(verify, output(&enabled, &["debug", "agent", "grimoire"]));
    available?;
    let check = result?;
    if !check.ok {
        return Err(explain(provider, &check.text));
    }
    if !tools_off(&check.stdout) {
        return Err(TOOLS_UNCONFIRMED.into());
    }
    let target = format!("{provider}/{model}");
    let mut child = opencode(&[provider], &["run", "--format", "json", "--agent", "grimoire", "--title", "Grimoire", "--model", &target])?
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
    let answered = read_events(provider, BufReader::new(stdout), tx).await?;
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(explain(provider, &stderr.final_text().await));
    }
    if !answered {
        return Err("OpenCode didn't finish the reply. Try again.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_text_models_for_the_selected_provider() {
        let entry = |provider: &str, id: &str, text: bool| {
            let data = json!({"providerID":provider, "id":id, "name":"Test", "capabilities":{"input":{"text":true},"output":{"text":text}}});
            format!("{provider}/{id}\n{data:#}\n")
        };
        let list = entry("openrouter", "vendor/model:free", true)
            + &entry("openrouter", "image", false)
            + &entry("openrouter", "openrouter/auto", true)
            + &entry("github-copilot", "test", true);
        let catalog = parse_catalog(&list, &["openrouter"]).unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog["openrouter"].len(), 1);
        assert_eq!(catalog["openrouter"][0].id, "vendor/model:free");
        assert!(parse_catalog("google/model\n{", &["google"]).is_err());
        assert!(!cloud_id("a/../b") && !cloud_id("a b") && !cloud_id("/x"));
        let config: Value = serde_json::from_str(&config(&["openrouter"])).unwrap();
        assert_eq!(config["enabled_providers"], json!(["openrouter"]));
        assert_eq!(config["agent"]["grimoire"]["permission"], json!({"*":"deny"}));
    }

    #[test]
    fn offers_named_copilot_models_only() {
        let list = parse_models("github-copilot/gpt-5.4-nano\ngithub-copilot/auto\ngithub-copilot/copilot-auto\nopencode/big-pickle\ngithub-copilot/claude-sonnet-4.5\ngithub-copilot/bad id\n");
        let ids: Vec<_> = list.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["claude-sonnet-4.5", "gpt-5.4-nano"]);
        assert!(!model_id("") && !model_id("gpt/../x") && !model_id("Auto"));
    }

    #[test]
    fn config_turns_tools_off_and_loads_only_copilot() {
        let config: Value = serde_json::from_str(&config(&[COPILOT])).unwrap();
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
        assert_eq!(read_events(COPILOT, stream.as_bytes(), &tx).await, Ok(true));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Delta("Hi".into()));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Usage { input: 8, output: 3 });
        assert_eq!(read_events(COPILOT, finish.as_bytes(), &tx).await, Ok(false));

        let tool = r#"{"type":"tool_use","part":{"tool":"bash"}}"#;
        let calls = r#"{"type":"step_finish","part":{"reason":"tool-calls"}}"#;
        for refused in [tool, calls] {
            assert_eq!(read_events(COPILOT, refused.as_bytes(), &tx).await, Err(TOOL_REFUSED.into()));
        }
        let error = r#"{"type":"error","error":{"name":"APIError","data":{"message":"quota exceeded"}}}"#;
        assert_eq!(read_events(COPILOT, error.as_bytes(), &tx).await, Err("GitHub Copilot couldn't reply: quota exceeded".into()));
    }

    #[test]
    fn explains_cloud_errors_without_echoing_request_details() {
        for (code, hint) in [(401, "account"), (402, "credits"), (429, "quota"), (503, "unavailable")] {
            let message = error_text("google", &json!({"data":{"message":"private detail", "statusCode":code}}));
            assert!(message.contains(hint));
            assert!(!message.contains("private detail"));
        }
    }

    #[test]
    fn says_to_sign_in_when_copilot_is_missing() {
        assert_eq!(explain(COPILOT, "Error: Provider not found: github-copilot"), NOT_SIGNED_IN);
        assert_eq!(explain(COPILOT, "Error: No providers found"), NOT_SIGNED_IN);
        assert!(!explain(COPILOT, "boom\n\nprivate detail\n").contains("private detail"));
    }
}
