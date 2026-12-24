//! One ACP v1 stdio session per turn. Grimoire owns the history and offers no client tools.
use super::{acp_registry::Launch, EventTx, ProviderEvent};
use serde_json::{json, Value};
use std::io;
use std::time::Duration;
use tokio::time::{sleep_until, timeout_at, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const TIMEOUT: &str = "The ACP agent timed out after five minutes.";
const CLOSED: &str = "The ACP agent stopped responding. Check its command and sign in through Terminal.";
const INVALID: &str = "The agent returned an invalid ACP response. Check the command in Models & plans.";

async fn send(writer: &mut (impl AsyncWrite + Unpin), message: Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).await.map_err(|_| CLOSED.to_string())
}

async fn turn(
    mut reader: impl AsyncBufRead + Unpin, mut writer: impl AsyncWrite + Unpin,
    cwd: &str, prompt: &str, tx: &EventTx, deadline: Instant,
) -> Result<(), String> {
    let mut session = String::new();
    let mut answered = false;
    let mut denied = false;
    for (id, method) in [(1, "initialize"), (2, "session/new"), (3, "session/prompt")] {
        let params = match id {
            1 => json!({"protocolVersion":1, "clientCapabilities":{}, "clientInfo":{"name":"grimoire","version":env!("CARGO_PKG_VERSION")}}),
            2 => json!({"cwd":cwd,"mcpServers":[]}),
            _ => json!({"sessionId":session,"prompt":[{"type":"text","text":prompt}]}),
        };
        send(&mut writer, json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await?;
        loop {
            let mut line = String::new();
            let mut bounded = (&mut reader).take(4 * 1024 * 1024);
            let size = tokio::select! {
                biased;
                _ = sleep_until(deadline), if id == 3 => {
                    send(&mut writer, json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}})).await?;
                    let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                    return Err(TIMEOUT.into());
                }
                size = bounded.read_line(&mut line) => size.map_err(|_| INVALID)?,
            };
            if size == 0 {
                return Err(CLOSED.into());
            }
            if !line.ends_with('\n') {
                return Err(INVALID.into());
            }
            let msg: Value = serde_json::from_str(&line).map_err(|_| INVALID)?;
            if msg["jsonrpc"] != "2.0" {
                return Err(INVALID.into());
            }
            if let Some(request) = msg["method"].as_str() {
                let args = &msg["params"];
                if !msg["id"].is_null() {
                    let response = if request == "session/request_permission" {
                        denied = true;
                        json!({"jsonrpc":"2.0","id":msg["id"],"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32601,"message":"Method not supported"}})
                    };
                    send(&mut writer, response).await?;
                } else if id == 3 && request == "session/update" && args["sessionId"] == session {
                    let update = &args["update"];
                    if update["sessionUpdate"] == "agent_message_chunk" && update["content"]["type"] == "text" {
                        let text = update["content"]["text"].as_str().ok_or(INVALID)?;
                        answered |= !text.trim().is_empty();
                        let _ = tx.send(ProviderEvent::Delta(text.into()));
                    }
                }
                continue;
            }
            if msg["id"] != id {
                return Err(INVALID.into());
            }
            if !msg["error"].is_null() {
                return Err(match msg["error"]["code"].as_i64() {
                    Some(-32000) => "Sign in with the agent's CLI in Terminal, then retry.".into(),
                    _ => format!("The agent rejected {method}. Check its ACP v1 support and account in Terminal."),
                });
            }
            let result = &msg["result"];
            match id {
                1 if result["protocolVersion"] != 1 => return Err("This agent doesn't support ACP v1.".into()),
                2 => session = result["sessionId"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)?.into(),
                3 => {
                    if let (Some(input), Some(output)) = (result["usage"]["inputTokens"].as_u64(), result["usage"]["outputTokens"].as_u64()) {
                        let _ = tx.send(ProviderEvent::Usage { input, output });
                    }
                    return match result["stopReason"].as_str() {
                        Some("end_turn") if answered => Ok(()),
                        _ if denied => Err("The agent asked for a tool permission that Grimoire doesn't grant over ACP.".into()),
                        Some("end_turn") => Err("The ACP agent returned no text.".into()),
                        Some("max_tokens") => Err("The agent reached its token limit.".into()),
                        _ => Err("The ACP agent stopped before completing the reply.".into()),
                    };
                }
                _ => {}
            }
            break;
        }
    }
    Err(INVALID.into())
}

// Package runners can leave the actual agent running after their own stdin closes.
pub(super) struct AgentGroup(pub(super) u32);

impl Drop for AgentGroup {
    fn drop(&mut self) {
        // SAFETY: the unreaped child is the leader of the new process group created below.
        unsafe { libc::killpg(self.0 as libc::pid_t, libc::SIGKILL) };
    }
}

pub async fn reply(launch: Launch, workspace: &str, messages: &[Value], tx: &EventTx) -> Result<(), String> {
    let mut command = super::command(&launch.program, workspace);
    command.env_clear().env("PATH", super::cli_path());
    for key in super::opencode::KEPT_VARS {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command.args(&launch.args).envs(&launch.env).process_group(0)
        .stderr(std::process::Stdio::null()).spawn().map_err(|err: io::Error| super::spawn_error(&launch.program, err))?;
    let _group = AgentGroup(child.id().ok_or(CLOSED)?);
    let output = BufReader::new(child.stdout.take().ok_or(CLOSED)?);
    let input = child.stdin.take().ok_or(CLOSED)?;
    let prompt = super::opencode::transcript(messages);
    // Give the agent two seconds to finish cancelling before the process group is stopped.
    let deadline = Instant::now() + Duration::from_secs(300);
    timeout_at(deadline + Duration::from_secs(2), turn(output, input, workspace, &prompt, tx, deadline))
        .await.map_err(|_| TIMEOUT.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_only_the_active_session_and_declines_client_tools() {
        let responses = [
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}),
            json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"ok"}}),
            json!({"jsonrpc":"2.0","id":3,"method":"session/request_permission"}),
            json!({"jsonrpc":"2.0","id":4,"method":"fs/read_text_file"}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"old","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"other"}}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ok","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}}}),
            json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":{"inputTokens":11,"outputTokens":2}}}),
        ];
        let stream: String = responses.iter().map(|v| format!("{v}\n")).collect();
        let mut sent = Vec::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        turn(stream.as_bytes(), &mut sent, "/work", "my message", &tx, Instant::now() + Duration::from_secs(5)).await.unwrap();
        let requests: Vec<Value> = std::str::from_utf8(&sent).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(requests[0]["params"]["clientCapabilities"], json!({}));
        assert_eq!(requests[1]["params"]["cwd"], "/work");
        assert_eq!(requests[2]["params"]["prompt"][0]["text"], "my message");
        assert_eq!(requests[3]["result"]["outcome"]["outcome"], "cancelled");
        assert_eq!(requests[4]["error"]["code"], -32601);
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Delta("hello".into()));
        assert_eq!(rx.try_recv().unwrap(), ProviderEvent::Usage { input: 11, output: 2 });
    }

    #[tokio::test]
    async fn cancels_a_timed_out_prompt_before_shutdown() {
        let (client, agent) = tokio::io::duplex(2048);
        let (input, output) = tokio::io::split(client);
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let peer = async {
            let mut agent = BufReader::new(agent);
            for (id, result) in [(1, json!({"protocolVersion":1})), (2, json!({"sessionId":"demo"}))] {
                send(&mut agent, json!({"jsonrpc":"2.0","id":id,"result":result})).await.unwrap();
            }
            let mut lines = agent.lines();
            for _ in 0..3 {
                lines.next_line().await.unwrap().unwrap();
            }
            let cancel = lines.next_line().await.unwrap().unwrap();
            serde_json::from_str::<Value>(&cancel).unwrap()
        };
        let run = turn(BufReader::new(input), output, "/work", "hello", &tx, Instant::now());
        let (result, cancel) = tokio::join!(tokio::time::timeout(Duration::from_secs(2), run), peer);
        assert_eq!(result.unwrap().unwrap_err(), TIMEOUT);
        assert_eq!(cancel["method"], "session/cancel");
        assert_eq!(cancel["params"]["sessionId"], "demo");
    }

    #[tokio::test]
    async fn withholds_prompt_when_negotiation_fails() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        for response in [json!({"result":{"protocolVersion":2}}), json!({"error":{"code":-32000}})] {
            let mut msg = response;
            msg["id"] = json!(1);
            msg["jsonrpc"] = json!("2.0");
            let mut sent = vec![];
            assert!(turn(format!("{msg}\n").as_bytes(), &mut sent, "/work", "secret", &tx, Instant::now()).await.is_err());
            assert!(!String::from_utf8(sent).unwrap().contains("secret"));
        }
    }
}
