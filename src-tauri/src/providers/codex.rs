use super::{launch, spawn_error, EventTx, IdleTimer, Lane, LaneSession, ModelOption, ProviderEvent, StderrTail};
use crate::db::{Access, Agent};
use crate::link::BoxFuture;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::oneshot;

const IDLE_EXIT: Duration = Duration::from_secs(10 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// How long getting ready for a call may keep other turns waiting.
const WARM_LIMIT: Duration = Duration::from_secs(10);

type Pending = Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>;

/// Numbers each app server Grimoire starts. JSON-RPC ids restart in every process, and several can
/// run at once (one per remote workspace) or one after another, so approval keys carry this too.
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub struct Route {
    tx: Option<EventTx>,
    turn_id: Option<String>,
    last_item: Option<String>,
    has_text: bool,
    /// The thread's token totals before this turn, from its first usage update.
    usage_base: Option<(u64, u64)>,
}

struct CodexProcess {
    serial: u64,
    stdin: tokio::sync::Mutex<ChildStdin>,
    child: Mutex<Option<Child>>,
    next_id: AtomicU64,
    pending: Pending,
    routes: Mutex<HashMap<String, Route>>,
    /// Threads this server has open, each with the skills signature it was opened with. None, or a
    /// different signature, means its settings or skills changed, so it opens again with new config.
    loaded: Mutex<HashMap<String, Option<String>>>,
    /// The skill root's signature as last sent with `skills/extraRoots/set`.
    skill_root: Mutex<Option<String>>,
}

impl CodexProcess {
    fn alive(&self) -> bool {
        self.child.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    fn kill(&self) {
        if let Some(mut child) = self.child.lock().ok().and_then(|mut c| c.take()) {
            let _ = child.start_kill();
        }
    }

    async fn write(&self, message: &Value) -> Result<(), String> {
        let line = message.to_string() + "\n";
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().map_err(|_| "codex state poisoned")?.insert(id, tx);
        if let Err(e) = self.write(&json!({ "id": id, "method": method, "params": params })).await {
            self.pending.lock().ok().map(|mut p| p.remove(&id));
            return Err(format!("codex is not responding: {e}"));
        }
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("codex stopped before it answered.".into()),
            Err(_) => {
                self.pending.lock().ok().map(|mut p| p.remove(&id));
                Err(format!("codex did not answer `{method}` in time."))
            }
        }
    }

    fn route_count(&self) -> usize {
        self.routes.lock().map(|r| r.len()).unwrap_or(0)
    }
}

#[derive(Default)]
pub struct Codex {
    process: tokio::sync::Mutex<Option<Arc<CodexProcess>>>,
    threads: Mutex<HashMap<String, String>>,
    idle: Arc<IdleTimer>,
    /// The other Mac this app server runs on, for familiars there. None runs it here.
    host: Option<String>,
    /// Turn starts take turns from working out skills to `turn/start`, so Codex never rescans the
    /// shared skill root between a thread getting its list of skills to turn off and its turn.
    turn_gate: tokio::sync::Mutex<()>,
}

/// "untrusted" makes Codex ask before commands it doesn't know are safe, so Grimoire's rules see them.
/// A check-in or memory review (`key`) never asks, since nobody is there to answer, so Codex keeps
/// every command in its sandbox.
fn approval_policy(key: &str) -> &'static str {
    if crate::permissions::active() && !crate::checkins::unattended(key) { "untrusted" } else { "never" }
}

/// `tools_key` is the familiar's id, or its side conversation's lane key, for Grimoire's tool server.
/// `skills` names the shared skills this familiar doesn't have on, which its thread turns off.
fn thread_params(agent: &Agent, tools_key: &str, skills: Option<&crate::skills::CodexSkills>) -> Value {
    let mut params = json!({
        "approvalPolicy": approval_policy(tools_key),
        // Approval requests come to Grimoire, not to Codex's own automatic reviewer.
        "approvalsReviewer": "user",
        "sandbox": match agent.access {
            Access::Workspace => "workspace-write",
            Access::Full => "danger-full-access",
        },
    });
    // On another Mac the app server already runs in the workspace, which may start with ~/.
    if agent.host.is_none() {
        params["cwd"] = json!(agent.workspace);
    }
    if let Some(model) = agent.model.as_deref().filter(|m| !m.is_empty()) {
        params["model"] = json!(model);
    }
    // The tool socket is on this Mac, so a familiar on another Mac runs without the tools.
    if let Some(tools) = crate::tools::server_command(tools_key).filter(|_| agent.host.is_none()) {
        // Codex refuses MCP calls that need approval under approvalPolicy "never", so pre-approve Grimoire's own tools.
        // Codex gives up on a tool call after 60 seconds by default; ask_familiar can wait minutes for a reply.
        let server = json!({
            "command": tools.command,
            "args": tools.args,
            "env": { (crate::tools::TOKEN_ENV): tools.token },
            "default_tools_approval_mode": "approve",
            "tool_timeout_sec": crate::tools::CALL_TIMEOUT_SECS,
        });
        let mut servers = serde_json::Map::from_iter([(crate::tools::SERVER_NAME.to_string(), server)]);
        // Each connector the familiar has on runs through its own relay; the person turned it on, so its tools are pre-approved too.
        for (name, id) in crate::connectors::servers_for(agent) {
            if let Some(relay) = crate::tools::connector_command(tools_key, &id) {
                servers.insert(name, json!({
                    "command": relay.command,
                    "args": relay.args,
                    "env": { (crate::tools::TOKEN_ENV): relay.token },
                    "default_tools_approval_mode": "approve",
                    "tool_timeout_sec": crate::tools::CALL_TIMEOUT_SECS,
                }));
            }
        }
        // Local servers the person turned on for this familiar, in its main chat only.
        for launch in crate::local_connectors::for_turn(agent, tools_key == agent.id) {
            if !servers.contains_key(&launch.key) {
                servers.insert(launch.key.clone(), crate::local_connectors::codex_server(&launch, &agent.workspace));
            }
        }
        params["config"] = json!({ "mcp_servers": servers });
    }
    if crate::checkins::unattended(tools_key) {
        // Whatever the person's own Codex config allows, an unattended turn's sandbox has no network
        // and writes only to the workspace.
        let sandbox = json!({ "network_access": false, "writable_roots": [], "exclude_tmpdir_env_var": true, "exclude_slash_tmp": true });
        match params.get_mut("config").and_then(Value::as_object_mut) {
            Some(config) => {
                config.insert("sandbox_workspace_write".into(), sandbox);
            }
            None => params["config"] = json!({ "sandbox_workspace_write": sandbox }),
        }
    }
    // Sent even when empty: a resumed thread without it keeps the list it started with.
    if let Some(skills) = skills.filter(|_| agent.host.is_none()) {
        let off: Vec<Value> = skills.disabled.iter().map(|path| json!({ "path": path, "enabled": false })).collect();
        if !params["config"].is_object() {
            params["config"] = json!({});
        }
        params["config"]["skills"] = json!({ "config": off });
    }
    if let Some(memory) = crate::briefing::session_prompt(agent) {
        params["developerInstructions"] = json!(memory);
    }
    params
}

/// Points the app server at Grimoire's shared skill root when what it holds changed since the last
/// time, which also makes Codex scan it again. A failure only costs this turn its skills.
async fn share_skill_root(process: &CodexProcess, skills: &crate::skills::CodexSkills) {
    let sent = process.skill_root.lock().ok().and_then(|s| s.clone());
    if sent.as_deref() == Some(skills.root_signature.as_str()) || (sent.is_none() && skills.root_signature.is_empty()) {
        return;
    }
    match process.request("skills/extraRoots/set", json!({ "extraRoots": [skills.root] })).await {
        Ok(_) => drop(process.skill_root.lock().map(|mut s| *s = Some(skills.root_signature.clone()))),
        Err(e) => eprintln!("Codex didn't take Grimoire's skills: {e}"),
    }
}

/// A turn's `input`: each image as a `localImage` Codex reads from disk, then the text.
fn turn_input(text: &str, images: &[PathBuf]) -> Value {
    let mut input: Vec<Value> = images.iter().map(|path| json!({ "type": "localImage", "path": path })).collect();
    if !text.is_empty() || input.is_empty() {
        input.push(json!({ "type": "text", "text": text, "text_elements": [] }));
    }
    Value::Array(input)
}

impl Codex {
    /// An app server on another Mac, started in one familiar's workspace there.
    pub fn on(host: &str) -> Self {
        Codex { host: Some(host.to_string()), ..Codex::default() }
    }

    async fn prepare_skills(&self, process: &CodexProcess, agent: &Agent) -> Result<Option<crate::skills::CodexSkills>, String> {
        // Skills live on this Mac, so only a local app server gets the shared skill root.
        let skills = match self.host {
            None => crate::skills::codex(agent)?,
            Some(_) => None,
        };
        if let Some(skills) = &skills {
            share_skill_root(process, skills).await;
        }
        Ok(skills)
    }

    /// Starts the app server and resumes an existing main thread ahead of a voice call's first turn.
    /// It never starts a thread, and lets other turns go ahead after `WARM_LIMIT`.
    pub async fn warm(self: &Arc<Self>, agent: &Agent) -> Result<(), String> {
        let process = self.ensure_process(&agent.workspace).await?;
        self.idle.cancel();
        let gate = self.turn_gate.lock().await;
        let result = tokio::time::timeout(WARM_LIMIT, async {
            let skills = self.prepare_skills(&process, agent).await?;
            if let Some(session) = agent.session_id.as_deref().filter(|s| !s.is_empty()) {
                let mut request = requests(&process);
                resume_thread_with(&process.loaded, agent, &agent.id, session, skills.as_ref(), &mut request).await?;
                if let Ok(mut threads) = self.threads.lock() {
                    threads.insert(agent.id.clone(), session.to_string());
                }
            }
            Ok(())
        })
        .await;
        drop(gate);
        self.arm_idle_if_unused(&process);
        result.unwrap_or_else(|_| Err("codex took too long to get ready for a call.".into()))
    }

    pub async fn start_turn(self: &Arc<Self>, agent: &Agent, text: &str, images: &[PathBuf], tx: EventTx) -> Result<(), String> {
        self.start_turn_in(agent, None, text, images, tx).await
    }

    /// Starts a turn in the familiar's main chat, or in a side conversation when `lane` names one.
    pub async fn start_turn_in(self: &Arc<Self>, agent: &Agent, lane: Option<&Lane>, text: &str, images: &[PathBuf], tx: EventTx) -> Result<(), String> {
        let process = self.ensure_process(&agent.workspace).await?;
        self.idle.cancel();
        let key = lane.map_or(&agent.id, |l| &l.key);
        let _gate = self.turn_gate.lock().await;
        let skills = self.prepare_skills(&process, agent).await.inspect_err(|_| self.arm_idle_if_unused(&process))?;
        let known = match lane.map(|l| &l.session) {
            None => agent.session_id.as_deref(),
            Some(LaneSession::Resume(id)) => Some(id.as_str()),
            Some(_) => None,
        };
        let thread_id = match self.open_thread(&process, agent, key, lane, skills.as_ref()).await {
            Ok((id, model)) => {
                if let Some(model) = model {
                    let _ = tx.send(ProviderEvent::Model(model));
                }
                id
            }
            Err(e) => {
                self.arm_idle_if_unused(&process);
                return Err(e);
            }
        };
        if known != Some(thread_id.as_str()) {
            let _ = tx.send(ProviderEvent::Session(thread_id.clone()));
        }
        if let Ok(mut threads) = self.threads.lock() {
            threads.insert(key.clone(), thread_id.clone());
        }
        if let Ok(mut routes) = process.routes.lock() {
            routes.insert(thread_id.clone(), Route { tx: Some(tx), ..Route::default() });
        }
        let mut params = json!({ "threadId": thread_id, "input": turn_input(text, images), "approvalPolicy": approval_policy(key), "approvalsReviewer": "user" });
        if let Some(model) = agent.model.as_deref().filter(|m| !m.is_empty()) {
            params["model"] = json!(model);
        }
        if let Some(effort) = agent.effort.as_deref().filter(|e| !e.is_empty()) {
            params["effort"] = json!(effort);
        }
        match process.request("turn/start", params).await {
            Ok(result) => {
                if let (Some(turn_id), Ok(mut routes)) = (result["turn"]["id"].as_str(), process.routes.lock()) {
                    if let Some(route) = routes.get_mut(&thread_id) {
                        route.turn_id = Some(turn_id.to_string());
                    }
                }
                Ok(())
            }
            Err(e) => {
                process.routes.lock().ok().map(|mut r| r.remove(&thread_id));
                self.arm_idle_if_unused(&process);
                Err(e)
            }
        }
    }

    pub async fn stop(&self, agent_id: &str) -> Result<(), String> {
        let Some(thread_id) = self.threads.lock().ok().and_then(|t| t.get(agent_id).cloned()) else {
            return Ok(());
        };
        let Some(process) = self.process.lock().await.clone() else { return Ok(()) };
        let turn_id = process
            .routes
            .lock()
            .ok()
            .and_then(|r| r.get(&thread_id).and_then(|route| route.turn_id.clone()));
        match turn_id {
            Some(turn_id) => process
                .request("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id }))
                .await
                .map(|_| ()),
            None => Ok(()),
        }
    }

    /// The account's plan limits, from `account/rateLimits/read`.
    pub async fn rate_limits(self: &Arc<Self>, cwd: &str) -> Result<Value, String> {
        let process = self.ensure_process(cwd).await?;
        let result = process.request("account/rateLimits/read", json!({ "excludeResetCreditDetails": true })).await;
        self.arm_idle_if_unused(&process);
        result
    }

    /// Makes the familiar's next turns resume with its current settings: its main thread and every
    /// side conversation's, so a lowered access level reaches them all.
    pub async fn reload_thread(&self, agent_id: &str) {
        let threads: Vec<String> = self
            .threads
            .lock()
            .map(|t| t.iter().filter(|(key, _)| crate::side::split(key).0 == agent_id).map(|(_, thread)| thread.clone()).collect())
            .unwrap_or_default();
        let process = self.process.lock().await.clone();
        if let Some(process) = process {
            if let Ok(mut loaded) = process.loaded.lock() {
                for (thread, signature) in loaded.iter_mut() {
                    if threads.contains(thread) {
                        *signature = None;
                    }
                }
            }
        }
    }

    pub fn forget(&self, agent_id: &str) {
        if let Ok(mut threads) = self.threads.lock() {
            threads.remove(agent_id);
        }
    }

    async fn open_thread(&self, process: &Arc<CodexProcess>, agent: &Agent, key: &str, lane: Option<&Lane>, skills: Option<&crate::skills::CodexSkills>) -> Result<(String, Option<String>), String> {
        open_thread_with(&process.loaded, agent, key, lane, skills, requests(process)).await
    }

    pub async fn list_models(self: &Arc<Self>, cwd: &str) -> Result<Vec<ModelOption>, String> {
        let process = self.ensure_process(cwd).await?;
        let result = process.request("model/list", json!({})).await;
        self.arm_idle_if_unused(&process);
        Ok(parse_models(&result?))
    }

    fn arm_idle_if_unused(self: &Arc<Self>, process: &Arc<CodexProcess>) {
        if process.route_count() > 0 {
            return;
        }
        let codex = self.clone();
        let target = process.clone();
        self.idle.arm(IDLE_EXIT, move || {
            tauri::async_runtime::spawn(async move {
                let mut slot = codex.process.lock().await;
                if slot.as_ref().is_some_and(|p| Arc::ptr_eq(p, &target)) && target.route_count() == 0 {
                    *slot = None;
                    target.kill();
                }
            });
        });
    }

    async fn ensure_process(self: &Arc<Self>, cwd: &str) -> Result<Arc<CodexProcess>, String> {
        let mut slot = self.process.lock().await;
        if let Some(process) = slot.as_ref().filter(|p| p.alive()) {
            return Ok(process.clone());
        }
        let mut child = launch(self.host.as_deref(), cwd, "codex", vec!["app-server".into()])
            .spawn()
            .map_err(|e| spawn_error("codex", e))?;
        let stdin = child.stdin.take().ok_or("codex has no stdin")?;
        let stdout = child.stdout.take().ok_or("codex has no stdout")?;
        let stderr = StderrTail::default();
        if let Some(err) = child.stderr.take() {
            stderr.collect(err);
        }
        let process = Arc::new(CodexProcess {
            serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
            stdin: tokio::sync::Mutex::new(stdin),
            child: Mutex::new(Some(child)),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            routes: Mutex::new(HashMap::new()),
            loaded: Mutex::new(HashMap::new()),
            skill_root: Mutex::new(None),
        });

        let reader = process.clone();
        let codex = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                codex.handle_message(&reader, message).await;
            }
            reader.kill();
            let detail = stderr.final_text().await;
            let reason = if detail.is_empty() { "codex stopped unexpectedly.".to_string() } else { detail };
            if let Ok(mut pending) = reader.pending.lock() {
                for (_, waiter) in pending.drain() {
                    let _ = waiter.send(Err(reason.clone()));
                }
            }
            if let Ok(mut routes) = reader.routes.lock() {
                for (_, route) in routes.drain() {
                    if let Some(tx) = route.tx {
                        let _ = tx.send(ProviderEvent::Failed(reason.clone()));
                    }
                }
            }
        });

        let init = json!({ "clientInfo": { "name": "grimoire", "title": "Grimoire", "version": env!("CARGO_PKG_VERSION") }, "capabilities": null });
        process.request("initialize", init).await?;
        process.write(&json!({ "method": "initialized" })).await?;
        *slot = Some(process.clone());
        Ok(process)
    }

    async fn handle_message(self: &Arc<Self>, process: &Arc<CodexProcess>, message: Value) {
        let method = message.get("method").and_then(Value::as_str);
        match (message.get("id"), method) {
            (Some(id), Some(method)) => {
                let reply = match method {
                    "item/commandExecution/requestApproval" => {
                        // Grimoire's rules decide, which can mean waiting on the person, so answer off the reader.
                        let params = message.get("params").cloned().unwrap_or(Value::Null);
                        let thread = params["threadId"].as_str().unwrap_or_default().to_string();
                        let agent = self.threads.lock().ok().and_then(|t| t.iter().find(|(_, th)| **th == thread).map(|(a, _)| a.clone()));
                        let command = unwrap_shell(params["command"].as_str().unwrap_or_default()).to_string();
                        let (id, process) = (id.clone(), process.clone());
                        tauri::async_runtime::spawn(async move {
                            let allowed = match agent {
                                Some(key) if crate::checkins::unattended(&key) => false,
                                Some(key) => crate::permissions::check_command(crate::side::split(&key).0, &command, codex_request_key(process.serial, &id)).await,
                                None => false,
                            };
                            let decision = if allowed { "accept" } else { "decline" };
                            let _ = process.write(&json!({ "id": id, "result": { "decision": decision } })).await;
                        });
                        return;
                    }
                    "item/fileChange/requestApproval" => json!({ "id": id, "result": { "decision": "decline" } }),
                    _ => json!({ "id": id, "error": { "code": -32601, "message": "Grimoire does not support this request." } }),
                };
                let _ = process.write(&reply).await;
            }
            (Some(id), None) => {
                let waiter = id.as_u64().and_then(|id| process.pending.lock().ok()?.remove(&id));
                if let Some(waiter) = waiter {
                    let result = match message.get("error") {
                        Some(error) => Err(error["message"].as_str().unwrap_or("codex request failed").to_string()),
                        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = waiter.send(result);
                }
            }
            (None, Some("serverRequest/resolved")) => {
                // Codex settled a request on its own; take its card down.
                crate::permissions::withdraw(&codex_request_key(process.serial, &message["params"]["requestId"]));
            }
            (None, Some(method)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let Some(thread_id) = params.get("threadId").and_then(Value::as_str) else { return };
                let finished = {
                    let Ok(mut routes) = process.routes.lock() else { return };
                    let Some(route) = routes.get_mut(thread_id) else { return };
                    let (events, finished) = map_notification(method, &params, route);
                    if let Some(tx) = &route.tx {
                        for event in events {
                            let _ = tx.send(event);
                        }
                    }
                    if finished {
                        routes.remove(thread_id);
                    }
                    finished
                };
                if finished {
                    self.arm_idle_if_unused(process);
                }
            }
            (None, None) => {}
        }
    }
}

fn requests(process: &Arc<CodexProcess>) -> impl FnMut(&'static str, Value) -> BoxFuture<'static, Result<Value, String>> {
    let process = process.clone();
    move |method, params| {
        let process = process.clone();
        Box::pin(async move { process.request(method, params).await })
    }
}

/// What a familiar's thread was opened with. A change to its access, skills or local servers opens the
/// thread again with the new config.
fn thread_signature(agent: &Agent, skills: Option<&crate::skills::CodexSkills>) -> String {
    format!("{:?}|{}{}", agent.access, skills.map_or("", |s| s.signature.as_str()), crate::local_connectors::signature(agent))
}

/// Resumes the thread `saved` unless it's already open with the familiar's current settings, and
/// returns the model Codex named.
async fn resume_thread_with<F, Fut>(
    loaded: &Mutex<HashMap<String, Option<String>>>,
    agent: &Agent,
    key: &str,
    saved: &str,
    skills: Option<&crate::skills::CodexSkills>,
    request: &mut F,
) -> Result<Option<String>, String>
where
    F: FnMut(&'static str, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let signature = thread_signature(agent, skills);
    let open_here = loaded.lock().map(|l| l.get(saved).cloned()).unwrap_or(None);
    match open_here {
        Some(Some(opened_with)) if opened_with == signature => return Ok(None),
        // Codex keeps a thread's first config across resumes while it's subscribed, so let go
        // of it first; the resume below subscribes again with the new config.
        Some(_) => drop(request("thread/unsubscribe", json!({ "threadId": saved })).await),
        None => {}
    }
    // Codex may still open it after this stops waiting, so until it answers the next turn lets go of it first.
    let note = |with: Option<String>| drop(loaded.lock().map(|mut l| l.insert(saved.to_string(), with)));
    note(None);
    let mut params = thread_params(agent, key, skills);
    params["threadId"] = json!(saved);
    let result = request("thread/resume", params).await?;
    note(Some(signature));
    Ok(result["model"].as_str().map(str::to_string))
}

async fn open_thread_with<F, Fut>(
    loaded: &Mutex<HashMap<String, Option<String>>>,
    agent: &Agent,
    key: &str,
    lane: Option<&Lane>,
    skills: Option<&crate::skills::CodexSkills>,
    mut request: F,
) -> Result<(String, Option<String>), String>
where
    F: FnMut(&'static str, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let model_of = |result: &Value| result["model"].as_str().map(str::to_string);
    let signature = thread_signature(agent, skills);
    let opened = |id: &str| drop(loaded.lock().map(|mut l| l.insert(id.to_string(), Some(signature.clone()))));
    let strict_fork = crate::checkins::is_review(key);
    let (saved, fork) = match lane.map(|l| &l.session) {
        None => (agent.session_id.as_deref(), None),
        Some(LaneSession::Resume(id)) => (Some(id.as_str()), None),
        Some(LaneSession::Fork(id)) => (None, Some(id.as_str())),
        Some(LaneSession::Fresh) => (None, None),
    };
    if strict_fork && fork.is_none() {
        return Err("codex memory review requires forking the prior chat thread".into());
    }
    if let Some(saved) = saved {
        if let Ok(model) = resume_thread_with(loaded, agent, key, saved, skills, &mut request).await {
            return Ok((saved.to_string(), model));
        }
    }
    if let Some(main) = fork {
        if strict_fork && main.trim().is_empty() {
            return Err("codex memory review has no thread id to fork".into());
        }
        let mut params = thread_params(agent, key, skills);
        params["threadId"] = json!(main);
        params["excludeTurns"] = json!(true);
        if strict_fork {
            params["sandbox"] = json!("read-only");
            params["config"]["mcp_servers"] = json!({});
            params["config"]["web_search"] = json!("disabled");
        }
        // Ordinary side conversations fall back to a fresh thread when Codex can't copy the main one.
        // Memory reviews must fail instead so a chat is never marked reviewed without its history.
        match request("thread/fork", params).await {
            Ok(result) => {
                if let Some(id) = result["thread"]["id"].as_str().filter(|id| !id.trim().is_empty()) {
                    if strict_fork && id == main {
                        return Err("codex memory review refused to run on the unforked main thread".into());
                    }
                    opened(id);
                    return Ok((id.to_string(), model_of(&result)));
                }
                if strict_fork {
                    return Err("codex returned no forked thread id for memory review".into());
                }
            }
            Err(e) if strict_fork => return Err(format!("codex could not fork the chat for memory review: {e}")),
            Err(_) => {}
        }
    }
    let result = request("thread/start", thread_params(agent, key, skills)).await?;
    let id = result["thread"]["id"].as_str().ok_or("codex returned no thread id")?.to_string();
    opened(&id);
    Ok((id, model_of(&result)))
}

/// The approval id for request `id` from app server `serial`, so a later `serverRequest/resolved`
/// from the same server can find it.
fn codex_request_key(serial: u64, id: &Value) -> String {
    format!("codex-{serial}-{id}")
}

fn unwrap_shell(command: &str) -> &str {
    let Some((shell, rest)) = command.split_once(" -lc ").or_else(|| command.split_once(" -c ")) else {
        return command;
    };
    if !matches!(shell.rsplit('/').next(), Some("zsh" | "bash" | "sh")) {
        return command;
    }
    let rest = rest.trim();
    for quote in ['\'', '"'] {
        if let Some(inner) = rest.strip_prefix(quote).and_then(|r| r.strip_suffix(quote)) {
            return inner;
        }
    }
    rest
}

pub fn parse_models(result: &Value) -> Vec<ModelOption> {
    let str_of = |v: &Value| v.as_str().map(str::to_string);
    result["data"]
        .as_array()
        .map(|models| {
            models
                .iter()
                .filter(|m| !m["hidden"].as_bool().unwrap_or(false))
                .filter_map(|m| {
                    Some(ModelOption {
                        id: str_of(&m["model"]).or_else(|| str_of(&m["id"]))?,
                        name: str_of(&m["displayName"]).unwrap_or_default(),
                        description: str_of(&m["description"]).unwrap_or_default(),
                        efforts: m["supportedReasoningEfforts"]
                            .as_array()
                            .map(|e| e.iter().filter_map(|o| str_of(&o["reasoningEffort"])).collect())
                            .unwrap_or_default(),
                        default_effort: str_of(&m["defaultReasoningEffort"]),
                        is_default: m["isDefault"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tool_label(item: &Value) -> Option<String> {
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match item.get("type").and_then(Value::as_str)? {
        "commandExecution" => Some(format!("$ {}", unwrap_shell(&text("command")))),
        "fileChange" => {
            let paths: Vec<&str> = item["changes"]
                .as_array()
                .map(|c| c.iter().filter_map(|c| c["path"].as_str()).collect())
                .unwrap_or_default();
            Some(format!("Edit {}", paths.join(", ")))
        }
        // Grimoire adds its own row that opens the side conversation.
        "mcpToolCall" if text("server") == crate::tools::SERVER_NAME && matches!(text("tool").as_str(), "ask_familiar" | "message_familiar" | "start_helper") => {
            Some(String::new())
        }
        "mcpToolCall" => Some(format!("{}.{}", text("server"), text("tool"))),
        "dynamicToolCall" => Some(text("tool")),
        "webSearch" => Some("Web search".into()),
        _ => None,
    }
}

pub fn map_notification(method: &str, params: &Value, route: &mut Route) -> (Vec<ProviderEvent>, bool) {
    match method {
        "item/agentMessage/delta" => {
            let delta = params["delta"].as_str().unwrap_or_default();
            let item = params["itemId"].as_str().map(str::to_string);
            let mut events = Vec::new();
            if route.has_text && route.last_item != item {
                events.push(ProviderEvent::Delta("\n\n".into()));
            }
            route.last_item = item;
            if !delta.is_empty() {
                route.has_text = true;
                events.push(ProviderEvent::Delta(delta.to_string()));
            }
            (events, false)
        }
        "item/started" => (tool_label(&params["item"]).map(ProviderEvent::Tool).into_iter().collect(), false),
        "thread/tokenUsage/updated" => {
            // `total` covers the whole thread and `last` the latest model call, so the first update of a
            // turn tells where the turn started.
            let tokens = |b: &Value| (b["inputTokens"].as_u64().unwrap_or(0), b["outputTokens"].as_u64().unwrap_or(0));
            let (total, last) = (tokens(&params["tokenUsage"]["total"]), tokens(&params["tokenUsage"]["last"]));
            let base = *route.usage_base.get_or_insert((total.0.saturating_sub(last.0), total.1.saturating_sub(last.1)));
            (vec![ProviderEvent::Usage { input: total.0.saturating_sub(base.0), output: total.1.saturating_sub(base.1) }], false)
        }
        "turn/completed" => {
            let turn = &params["turn"];
            let event = match turn["status"].as_str() {
                Some("interrupted") => ProviderEvent::Stopped,
                Some("failed") if turn["error"]["codexErrorInfo"] == "usageLimitExceeded" => {
                    let detail = turn["error"]["message"].as_str().unwrap_or_default();
                    ProviderEvent::Failed(format!("Usage limit reached. {detail}").trim().into())
                }
                Some("failed") => ProviderEvent::Failed(
                    turn["error"]["message"].as_str().unwrap_or("codex could not finish the turn.").to_string(),
                ),
                _ => ProviderEvent::Done,
            };
            (vec![event], true)
        }
        _ => (vec![], false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_images_as_local_images_before_the_text() {
        let input = turn_input("What's this?", &[PathBuf::from("/data/attachments/4/shot.png")]);
        assert_eq!(
            input,
            json!([
                { "type": "localImage", "path": "/data/attachments/4/shot.png" },
                { "type": "text", "text": "What's this?", "text_elements": [] }
            ])
        );
        assert_eq!(turn_input("", &[PathBuf::from("/a.png")]), json!([{ "type": "localImage", "path": "/a.png" }]));
        assert_eq!(turn_input("hi", &[]), json!([{ "type": "text", "text": "hi", "text_elements": [] }]));
    }

    fn run(steps: &[(&str, Value)]) -> (Vec<ProviderEvent>, bool) {
        let mut route = Route::default();
        let mut events = Vec::new();
        let mut finished = false;
        for (method, params) in steps {
            let (mut e, done) = map_notification(method, params, &mut route);
            events.append(&mut e);
            finished = done;
        }
        (events, finished)
    }

    #[test]
    fn counts_only_this_turns_tokens() {
        let usage = |total: (u64, u64), last: (u64, u64)| {
            json!({ "threadId": "t", "turnId": "u", "tokenUsage": {
                "total": { "inputTokens": total.0, "outputTokens": total.1 },
                "last": { "inputTokens": last.0, "outputTokens": last.1 } } })
        };
        // The thread had 1000 in and 200 out before this turn; the turn makes two model calls.
        let (events, _) = run(&[("thread/tokenUsage/updated", usage((1300, 250), (300, 50))), ("thread/tokenUsage/updated", usage((1700, 300), (400, 50)))]);
        assert_eq!(events.last(), Some(&ProviderEvent::Usage { input: 700, output: 100 }));
    }

    #[test]
    fn streams_text_and_tools() {
        let (events, finished) = run(&[
            ("item/agentMessage/delta", json!({"threadId":"t","itemId":"m1","delta":"Looking"})),
            ("item/started", json!({"threadId":"t","item":{"type":"commandExecution","id":"c1","command":"ls"}})),
            ("item/started", json!({"threadId":"t","item":{"type":"fileChange","id":"f1","changes":[{"path":"a.rs"},{"path":"b.rs"}]}})),
            ("item/started", json!({"threadId":"t","item":{"type":"reasoning","id":"r1"}})),
            ("item/started", json!({"threadId":"t","item":{"type":"mcpToolCall","id":"m","server":"grimoire","tool":"ask_familiar","arguments":{"familiar":"Scribe"}}})),
            ("item/started", json!({"threadId":"t","item":{"type":"mcpToolCall","id":"n","server":"grimoire","tool":"list_spells","arguments":{}}})),
            ("item/agentMessage/delta", json!({"threadId":"t","itemId":"m2","delta":"Done"})),
            ("item/agentMessage/delta", json!({"threadId":"t","itemId":"m2","delta":"!"})),
            ("turn/completed", json!({"threadId":"t","turn":{"status":"completed"}})),
        ]);
        assert!(finished);
        assert_eq!(
            events,
            vec![
                ProviderEvent::Delta("Looking".into()),
                ProviderEvent::Tool("$ ls".into()),
                ProviderEvent::Tool("Edit a.rs, b.rs".into()),
                ProviderEvent::Tool(String::new()),
                ProviderEvent::Tool("grimoire.list_spells".into()),
                ProviderEvent::Delta("\n\n".into()),
                ProviderEvent::Delta("Done".into()),
                ProviderEvent::Delta("!".into()),
                ProviderEvent::Done,
            ]
        );
    }

    #[test]
    fn approval_keys_tell_app_servers_apart() {
        let (one, two) = (NEXT_SERIAL.fetch_add(1, Ordering::Relaxed), NEXT_SERIAL.fetch_add(1, Ordering::Relaxed));
        assert_ne!(codex_request_key(one, &json!(0)), codex_request_key(two, &json!(0)), "both servers start counting at 0");
        assert_eq!(codex_request_key(one, &json!(0)), codex_request_key(one, &json!(0)));
        assert_ne!(codex_request_key(one, &json!(0)), codex_request_key(one, &json!("0")));
    }

    #[test]
    fn shows_commands_without_the_shell_wrapper() {
        assert_eq!(unwrap_shell("/bin/zsh -lc 'ls -la'"), "ls -la");
        assert_eq!(unwrap_shell("bash -lc \"pwd; git status\""), "pwd; git status");
        assert_eq!(unwrap_shell("/bin/sh -c echo hi"), "echo hi");
        assert_eq!(unwrap_shell("python -c 'print(1)'"), "python -c 'print(1)'");
        assert_eq!(unwrap_shell("cargo test"), "cargo test");
    }

    #[test]
    fn reads_the_model_catalog() {
        let result = json!({"data": [
            {"id": "gpt-6.2-sol", "model": "gpt-6.2-sol", "displayName": "GPT-6.2-Sol", "description": "Default",
             "hidden": false, "isDefault": true, "defaultReasoningEffort": "low",
             "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "high"}]},
            {"id": "secret", "model": "secret", "displayName": "Hidden", "hidden": true}
        ]});
        let models = parse_models(&result);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "GPT-6.2-Sol");
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert!(models[0].is_default);
    }

    #[test]
    fn maps_turn_end_states() {
        let failed = run(&[("turn/completed", json!({"turn":{"status":"failed","error":{"message":"quota"}}}))]);
        assert_eq!(failed.0, vec![ProviderEvent::Failed("quota".into())]);
        let limited = run(&[("turn/completed", json!({"turn":{"status":"failed","error":{"codexErrorInfo":"usageLimitExceeded","message":"Try at 2pm."}}}))]);
        assert_eq!(limited.0, vec![ProviderEvent::Failed("Usage limit reached. Try at 2pm.".into())]);
        let stopped = run(&[("turn/completed", json!({"turn":{"status":"interrupted","error":null}}))]);
        assert_eq!(stopped.0, vec![ProviderEvent::Stopped]);
    }

    #[test]
    fn check_ins_get_a_closed_sandbox() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "ci".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Workspace,
            session_id: None,
            avatar: crate::db::Avatar::for_seed("ci"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        db.insert_agent(&agent).unwrap();
        assert!(thread_params(&agent, "ci", None)["config"].get("sandbox_workspace_write").is_none(), "an ordinary turn keeps the person's config");
        let (_, chat) = crate::checkins::begin(&db, "ci", "checkin", "Check-in").unwrap();
        let key = crate::side::lane_key("ci", &chat);
        let params = thread_params(&agent, &key, None);
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(params["config"]["sandbox_workspace_write"]["network_access"], false);
        assert_eq!(params["config"]["sandbox_workspace_write"]["exclude_slash_tmp"], true);
        crate::checkins::release(&chat);
    }

    #[test]
    fn workspace_access_uses_the_sandbox() {
        let agent = Agent {
            id: "a".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Workspace,
            session_id: None,
            avatar: crate::db::Avatar::for_seed("a"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        let params = thread_params(&agent, &agent.id, None);
        assert_eq!(params["sandbox"], "workspace-write");
        assert_eq!(params["approvalPolicy"], "never");
        assert!(params.get("model").is_none());
        assert!(params.get("developerInstructions").is_none(), "no memory yet");
        assert_eq!(params["cwd"], "/tmp/ada");
        let remote = Agent { host: Some("me@studio.local".into()), workspace: "~/ada".into(), ..agent.clone() };
        assert!(thread_params(&remote, &remote.id, None).get("cwd").is_none(), "the remote app server runs in its workspace");

        let agent = Agent { id: "memory-codex".into(), ..agent };
        let dir = crate::memory::test_dir();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("memory-codex.md"), "Deploys go out on Fridays.").unwrap();
        let instructions = thread_params(&agent, &agent.id, None)["developerInstructions"].as_str().unwrap().to_string();
        assert!(instructions.contains("Deploys go out on Fridays."));
    }

    #[tokio::test]
    async fn ordinary_side_fork_falls_back_to_fresh_thread() {
        let agent = Agent {
            id: "side-codex".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Workspace,
            session_id: Some("main-thread".into()),
            avatar: crate::db::Avatar::for_seed("side-codex"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        let lane = Lane { key: crate::side::lane_key("side-codex", "ordinary-chat"), session: LaneSession::Fork("main-thread".into()) };
        let loaded = Mutex::new(HashMap::new());
        let mut calls = Vec::new();
        let result = open_thread_with(&loaded, &agent, &lane.key, Some(&lane), None, |method, params| {
            calls.push((method, params));
            async move {
                match method {
                    "thread/fork" => Err("thread not found".into()),
                    "thread/start" => Ok(json!({ "thread": { "id": "fresh-side" }, "model": "gpt-6.2-sol" })),
                    other => panic!("unexpected rpc {other}"),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(result, ("fresh-side".into(), Some("gpt-6.2-sol".into())));
        assert_eq!(calls.iter().map(|(m, _)| *m).collect::<Vec<_>>(), ["thread/fork", "thread/start"]);
        assert_eq!(calls[0].1["threadId"], "main-thread");
        assert_eq!(calls[0].1["excludeTurns"], true);
        assert!(loaded.lock().unwrap().contains_key("fresh-side"));

        // Missing thread id in fork reply also falls back for ordinary side conversations.
        let mut fallback_calls = Vec::new();
        let fallback = open_thread_with(&loaded, &agent, &lane.key, Some(&lane), None, |method, _| {
            fallback_calls.push(method);
            async move {
                match method {
                    "thread/fork" => Ok(json!({ "thread": {} })),
                    "thread/start" => Ok(json!({ "thread": { "id": "fresh-side-2" } })),
                    other => panic!("unexpected rpc {other}"),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(fallback, ("fresh-side-2".into(), None));
        assert_eq!(fallback_calls, ["thread/fork", "thread/start"]);
    }

    #[tokio::test]
    async fn changed_access_opens_a_loaded_thread_again() {
        let full = Agent {
            id: "access-codex".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Full,
            session_id: Some("main-thread".into()),
            avatar: crate::db::Avatar::for_seed("access-codex"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        let workspace = Agent { access: Access::Workspace, ..full.clone() };
        let loaded = Mutex::new(HashMap::new());
        let mut calls = Vec::new();
        for agent in [&full, &full, &workspace] {
            open_thread_with(&loaded, agent, &agent.id, None, None, |method, params| {
                calls.push(format!("{method} {}", params["sandbox"].as_str().unwrap_or_default()));
                async move { Ok(json!({ "thread": { "id": "main-thread" } })) }
            })
            .await
            .unwrap();
        }
        assert_eq!(calls, ["thread/resume danger-full-access", "thread/unsubscribe ", "thread/resume workspace-write"]);
    }

    #[tokio::test]
    async fn getting_ready_for_a_call_only_resumes_and_can_be_cut_short() {
        let agent = Agent {
            id: "warm-codex".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Full,
            session_id: Some("main-thread".into()),
            avatar: crate::db::Avatar::for_seed("warm-codex"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        let mut calls = Vec::new();
        let failed = resume_thread_with(&Mutex::new(HashMap::new()), &agent, &agent.id, "main-thread", None, &mut |method, _| {
            calls.push(method);
            async { Err::<Value, String>("no rollout found".into()) }
        })
        .await;
        assert!(failed.is_err());
        assert_eq!(calls, ["thread/resume"], "no thread is started for a call that may never need it");

        let loaded = Mutex::new(HashMap::new());
        let mut stalled = |_: &'static str, _: Value| std::future::pending::<Result<Value, String>>();
        let resume = resume_thread_with(&loaded, &agent, &agent.id, "main-thread", None, &mut stalled);
        assert!(tokio::time::timeout(Duration::from_millis(5), resume).await.is_err());
        let mut calls = Vec::new();
        open_thread_with(&loaded, &agent, &agent.id, None, None, |method, _| {
            calls.push(method);
            async { Ok(json!({})) }
        })
        .await
        .unwrap();
        assert_eq!(calls, ["thread/unsubscribe", "thread/resume"], "Codex may have opened it late, with older settings");
    }

    #[tokio::test]
    async fn codex_memory_review_fails_strictly_when_fork_fails() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "rev-codex".into(),
            name: "Ada".into(),
            provider: crate::db::Provider::Codex,
            model: None,
            workspace: "/tmp/ada".into(),
            access: Access::Workspace,
            session_id: Some("main-thread".into()),
            avatar: crate::db::Avatar::for_seed("rev-codex"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: 0,
        };
        db.insert_agent(&agent).unwrap();
        let prior_chat = crate::chats::start(&db, "rev-codex").unwrap().id;
        db.set_chat_session(&prior_chat, "main-thread").unwrap();
        for text in ["1", "2", "3", "4"] {
            db.insert_message_in(&prior_chat, "rev-codex", "user", text, "done", None).unwrap();
        }
        let through = crate::checkins::review_due(&db, &prior_chat).unwrap().unwrap();
        let (_, review_chat) = crate::checkins::begin(&db, "rev-codex", "review", "Memory review").unwrap();
        let key = crate::side::lane_key("rev-codex", &review_chat);
        let lane = Lane { key: key.clone(), session: LaneSession::Fork("main-thread".into()) };
        let loaded = Mutex::new(HashMap::new());

        // 1. RPC error on thread/fork must fail, never call thread/start, and never mark the chat reviewed.
        let mut calls = Vec::new();
        let err = open_thread_with(&loaded, &agent, &key, Some(&lane), None, |method, _| {
            calls.push(method);
            async move {
                match method {
                    "thread/fork" => Err("thread lost".into()),
                    other => panic!("memory review must not call {other}"),
                }
            }
        })
        .await
        .unwrap_err();
        assert!(err.contains("could not fork"), "{err}");
        assert_eq!(calls, ["thread/fork"]);
        crate::checkins::reviewed_at(&db, &prior_chat, through, &crate::helpers::Ending::Failed(err), 10_000);
        assert_eq!(
            crate::checkins::review_due(&db, &prior_chat).unwrap(),
            Some(through),
            "fork failure must never mark the prior chat reviewed"
        );

        // 2. Missing thread id on thread/fork must fail and never call thread/start.
        let err = open_thread_with(&loaded, &agent, &key, Some(&lane), None, |method, _| async move {
            match method {
                "thread/fork" => Ok(json!({ "thread": {} })),
                other => panic!("memory review must not call {other}"),
            }
        })
        .await
        .unwrap_err();
        assert!(err.contains("no forked thread id"), "{err}");

        // 3. Returning the unforked main thread id must be rejected.
        let err = open_thread_with(&loaded, &agent, &key, Some(&lane), None, |method, _| async move {
            match method {
                "thread/fork" => Ok(json!({ "thread": { "id": "main-thread" } })),
                other => panic!("memory review must not call {other}"),
            }
        })
        .await
        .unwrap_err();
        assert!(err.contains("unforked main thread"), "{err}");

        // 4. Fresh session on a memory review lane is refused without calling thread/start.
        let fresh_lane = Lane { key: key.clone(), session: LaneSession::Fresh };
        let err = open_thread_with(&loaded, &agent, &key, Some(&fresh_lane), None, |method, _| async move {
            panic!("memory review must not call {method}");
        })
        .await
        .unwrap_err();
        assert!(err.contains("requires forking"), "{err}");

        // 5. Valid fork succeeds and records the forked thread id without calling thread/start.
        let ok = open_thread_with(&loaded, &agent, &key, Some(&lane), None, |method, params| async move {
            assert_eq!(method, "thread/fork");
            assert_eq!(params["threadId"], "main-thread");
            assert_eq!(params["excludeTurns"], true);
            assert_eq!(params["sandbox"], "read-only");
            assert_eq!(params["config"]["mcp_servers"], json!({}));
            Ok(json!({ "thread": { "id": "forked-review" }, "model": "gpt-6.2-sol" }))
        })
        .await
        .unwrap();
        assert_eq!(ok, ("forked-review".into(), Some("gpt-6.2-sol".into())));
        assert!(loaded.lock().unwrap().contains_key("forked-review"));

        crate::checkins::release(&review_chat);
    }
}
