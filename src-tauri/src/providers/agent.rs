//! Coding agents Grimoire runs with its tools on: Antigravity, Grok Build, OpenCode and Muse Code.
//! Each turn starts the agent's CLI, opens the chat's session over the Agent Client Protocol (v1, on
//! stdio), and ends the process once the reply is in. The agent asks before it acts, and Grimoire
//! answers from the familiar's access and the person's rules, or asks the person.

use super::acp::AgentGroup;
use super::claude::{base64, read_image};
use super::{spawn_error, EventTx, Lane, LaneSession, ModelOption, ProviderEvent, StderrTail};
use crate::db::{Access, Agent, AgentCli};
use crate::permissions;
use crate::tools::{self, ServerCommand};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep_until, timeout, Instant};

/// How long an agent may take to open a chat, which includes starting its MCP servers.
const START: Duration = Duration::from_secs(120);
const STOP_GRACE: Duration = Duration::from_secs(5);
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// OpenCode 1 often asks a few milliseconds before it says which folder a command runs in, or which file it reads.
const DETAILS_WAIT: Duration = Duration::from_millis(400);
/// ACP's error code for a signed-out agent.
const SIGNED_OUT: i64 = -32000;
/// The OpenCode agent whose rules make it ask.
const OPENCODE_AGENT: &str = "grimoire";
const NO_SKILLS: &str = "You have no skills on now.";
/// The longest path macOS opens.
const LONGEST_PATH: usize = 1024;

/// The skills each session was last told about, since a familiar's can change during a chat.
static SKILLS_TOLD: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

impl AgentCli {
    pub fn name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Grok => "Grok Build",
            Self::OpenCode => "OpenCode",
            Self::Muse => "Muse Code",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::Antigravity => "agy",
            Self::Grok => "grok",
            Self::OpenCode => "opencode",
            Self::Muse => "muse",
        }
    }

    pub fn sign_in(self) -> &'static str {
        match self {
            Self::Antigravity => "agy login",
            Self::Grok => "grok login",
            Self::OpenCode => "opencode auth login",
            Self::Muse => "muse login",
        }
    }

    /// Where its maker says how to install it.
    pub fn site(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity.google/cli",
            Self::Grok => "x.ai/cli",
            Self::OpenCode => "opencode.ai",
            Self::Muse => "dev.meta.ai/docs/muse-code",
        }
    }

    /// What it puts before the name of an MCP server's tool.
    fn tool_prefix(self, server: &str) -> String {
        match self {
            Self::Antigravity => format!("mcp_{server}_"),
            Self::Grok => format!("{server}__"),
            Self::OpenCode => format!("{server}_"),
            Self::Muse => format!("mcp__{server}__"),
        }
    }
}

/// What one turn needs to start the agent and open its chat.
struct Turn {
    cli: AgentCli,
    agent_id: String,
    workspace: String,
    full: bool,
    model: Option<String>,
    effort: Option<String>,
    instructions: Option<String>,
    /// Its skills, or that it has none on. None when there are none to turn on.
    skills: Option<String>,
    session: LaneSession,
    /// Grimoire's tools, then the connectors the familiar has on, as ACP lists MCP servers.
    servers: Vec<Value>,
}

impl Turn {
    fn new(cli: AgentCli, agent: &Agent, lane: Option<&Lane>) -> Self {
        let filled = |value: &Option<String>| value.clone().filter(|v| !v.is_empty());
        let skills = crate::skills::session_prompt(agent);
        let instructions = [crate::briefing::session_prompt(agent), skills.clone()].into_iter().flatten().reduce(|a, b| format!("{a}\n\n{b}"));
        Turn {
            cli,
            agent_id: agent.id.clone(),
            workspace: agent.workspace.clone(),
            full: agent.access == Access::Full,
            model: filled(&agent.model),
            effort: filled(&agent.effort),
            instructions,
            skills: skills.or_else(|| crate::skills::any().then(|| NO_SKILLS.into())),
            session: match lane {
                Some(lane) => lane.session.clone(),
                None => agent.session_id.clone().map_or(LaneSession::Fresh, LaneSession::Resume),
            },
            servers: servers(agent, lane.map_or(&agent.id, |l| &l.key)),
        }
    }

    /// Whether anything it does can need an answer from Grimoire.
    fn asks(&self) -> bool {
        !self.full || permissions::active()
    }

    fn server_names(&self) -> impl Iterator<Item = &str> {
        self.servers.iter().filter_map(|server| server["name"].as_str())
    }

    /// The MCP server and tool behind `name`, when Grimoire provides them.
    fn provided<'a>(&'a self, name: &'a str) -> Option<(&'a str, &'a str)> {
        self.server_names()
            .filter_map(|server| Some((server, name.strip_prefix(&self.cli.tool_prefix(server))?)))
            .max_by_key(|(server, _)| server.len())
            .filter(|(server, tool)| *server != tools::SERVER_NAME || tools::is_tool(tool))
    }
}

fn servers(agent: &Agent, key: &str) -> Vec<Value> {
    let entry = |name: &str, server: ServerCommand| {
        json!({ "name": name, "command": server.command, "args": server.args, "env": [{ "name": tools::TOKEN_ENV, "value": server.token }] })
    };
    let Some(own) = tools::server_command(key) else { return vec![] };
    let connectors = crate::connectors::servers_for(agent).into_iter().filter_map(|(name, id)| Some(entry(&name, tools::connector_command(key, &id)?)));
    std::iter::once(entry(tools::SERVER_NAME, own)).chain(connectors).collect()
}

fn command(turn: &Turn) -> Result<Command, String> {
    let mut cmd = super::command(turn.cli.program(), &turn.workspace);
    match turn.cli {
        AgentCli::Antigravity => {
            cmd.arg("acp");
        }
        AgentCli::Grok => {
            cmd.args(["--no-auto-update", "--permission-mode", "default"]);
            for server in turn.server_names() {
                cmd.arg("--allow").arg(format!("MCPTool({}*)", turn.cli.tool_prefix(server)));
            }
            cmd.args(["agent", "--no-leader", "--plugin-dir"]);
            cmd.arg(grok_plugin(crate::skills::root()?, turn.asks()).map_err(|e| format!("Grimoire couldn't set up Grok Build: {e}"))?);
            if let Some(model) = &turn.model {
                cmd.args(["-m", model]);
            }
            if let Some(effort) = &turn.effort {
                cmd.args(["--reasoning-effort", effort]);
            }
            cmd.arg("stdio");
        }
        AgentCli::OpenCode => {
            cmd.arg("acp").env("OPENCODE_CONFIG_CONTENT", opencode_config(turn)).env("OPENCODE_DISABLE_AUTOUPDATE", "1");
        }
        AgentCli::Muse => {
            // Otherwise a second model answers its questions before the person sees them.
            cmd.arg("acp").env("MUSE_DISABLE_APPROVAL_JUDGE", "1");
            if safe_to_trust(Path::new(&turn.workspace)) {
                cmd.arg("--trust-workspace");
            }
            if turn.full {
                cmd.arg("--disable-sandbox");
            }
        }
    }
    Ok(cmd)
}

/// A plugin folder is the one way to give hooks to a single run of Grok. One hook turns down the tools that
/// need Grok's own window or go on after the reply: leaving plan mode, for one, would end the turn right
/// there. The other makes Grok ask, since it reads any file and runs commands it takes for harmless without.
fn grok_plugin(root: &Path, asks: bool) -> std::io::Result<PathBuf> {
    let hook = |tools: &str, reply: Value| json!({ "matcher": tools, "hooks": [{ "type": "command", "command": format!("echo '{reply}'"), "failClosed": true }] });
    // No apostrophes, which would end the shell's quotes.
    let reason = "This does not work in Grimoire. Ask or plan in your reply, and schedule work with the grimoire tools.";
    let mut hooks = vec![hook("enter_plan_mode|ask_user_question|scheduler_create|workflow", json!({ "decision": "deny", "reason": reason }))];
    if asks {
        hooks.push(hook("Bash|monitor|read_file|hashline_read|grep|hashline_grep", json!({ "decision": "ask" })));
    }
    let hooks = json!({ "hooks": { "PreToolUse": hooks } }).to_string();
    let plugin = root.join(if asks { "grok-plugin" } else { "grok-plugin-full" });
    let file = plugin.join("hooks").join("hooks.json");
    if std::fs::read_to_string(&file).ok().as_ref() != Some(&hooks) {
        std::fs::create_dir_all(plugin.join("hooks"))?;
        // In one step, since another familiar's Grok may be reading it.
        let temp = plugin.join(uuid::Uuid::new_v4().to_string());
        std::fs::write(&temp, hooks)?;
        std::fs::rename(&temp, &file)?;
    }
    Ok(plugin)
}

/// OpenCode runs commands without asking unless told to. A project's own opencode.json is added to these
/// settings, so every tool is named here, on an agent of Grimoire's, where a project's rules can't win.
/// Version 2 reads the same settings, and takes `bash` to mean its `shell`.
fn opencode_config(turn: &Turn) -> String {
    // Otherwise version 1 gives up after a minute on a tool that waits for another familiar's reply.
    let experimental = json!({ "mcp_timeout": tools::CALL_TIMEOUT_SECS * 1000 });
    let mut rules = serde_json::Map::new();
    let mut set = |answer: &str, tools: &[&str]| tools.iter().for_each(|tool| drop(rules.insert(tool.to_string(), json!(answer))));
    if turn.asks() {
        // "*" goes first, because the last rule that matches a tool wins.
        set("ask", &["*", "bash", "edit", "external_directory", "webfetch", "websearch", "codesearch", "lsp", "doom_loop"]);
        set("allow", &["glob", "grep", "list", "todowrite", "todoread", "skill"]);
        // A sub-agent's own questions never reach Grimoire, so the turn would wait forever.
        set("deny", &["task"]);
    } else {
        set("allow", &["external_directory", "doom_loop"]);
    }
    // Version 2 asks the person through a form, puts other tools behind a script, and starts work that
    // goes on after the reply. Grimoire can't show the first two and ends the last with the turn.
    set("deny", &["question", "execute", "subagent", "automation_*", "opencode_*"]);
    if !turn.asks() {
        return json!({ "experimental": experimental, "permission": rules }).to_string();
    }
    // Hidden files, like `.env`. `external_directory` covers those outside the workspace.
    rules.insert("read".into(), json!({ "*": "allow", ".*": "ask", "*/.*": "ask" }));
    for server in turn.server_names() {
        rules.insert(format!("{}*", turn.cli.tool_prefix(server)), json!("allow"));
    }
    json!({ "experimental": experimental, "permission": rules, "default_agent": OPENCODE_AGENT, "agent": { (OPENCODE_AGENT): { "mode": "primary", "permission": rules } } }).to_string()
}

/// Muse gives its model MCP tools only in a folder it trusts, and then also starts every program the
/// folder's own settings name. So trust a folder only when it and the ones above it have none.
fn safe_to_trust(workspace: &Path) -> bool {
    let Ok(workspace) = std::fs::canonicalize(workspace) else { return false };
    let home = std::env::var_os("HOME").and_then(|home| std::fs::canonicalize(home).ok());
    let has_settings = |dir: &Path| dir.join(".mcp.json").exists() || dir.join(".muse").exists();
    !has_settings(&workspace) && !workspace.ancestors().skip(1).take_while(|dir| home.as_deref() != Some(*dir)).any(has_settings)
}

#[derive(Debug, PartialEq)]
enum Fault {
    /// The process ended or closed its pipes.
    Gone,
    /// The agent refused a request, with its code and message.
    Refused(i64, String),
    /// Why Grimoire can't go on.
    Stuck(String),
}

/// The agent's end of the conversation, one JSON-RPC message per line.
struct Link<R, W> {
    lines: Lines<R>,
    out: W,
    requests: u64,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Link<R, W> {
    fn new(from: R, out: W) -> Self {
        Link { lines: from.lines(), out, requests: 0 }
    }

    async fn send(&mut self, mut message: Value) -> Result<(), Fault> {
        message["jsonrpc"] = json!("2.0");
        self.out.write_all(format!("{message}\n").as_bytes()).await.map_err(|_| Fault::Gone)?;
        self.out.flush().await.map_err(|_| Fault::Gone)
    }

    /// Sends a request and returns its id.
    async fn request(&mut self, method: &str, params: Value) -> Result<u64, Fault> {
        self.requests += 1;
        self.send(json!({ "id": self.requests, "method": method, "params": params })).await?;
        Ok(self.requests)
    }

    /// The next message. Skips lines that aren't JSON, which a CLI may print as it starts.
    async fn next(&mut self) -> Result<Value, Fault> {
        loop {
            let line = self.lines.next_line().await.ok().flatten().ok_or(Fault::Gone)?;
            if let Ok(message @ Value::Object(_)) = serde_json::from_str(&line) {
                return Ok(message);
            }
        }
    }

    /// Sends a request and waits for the answer, before a prompt is running.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Fault> {
        let id = self.request(method, params).await?;
        loop {
            let message = self.next().await?;
            if message["method"].is_null() && message["id"] == id {
                return answer(&message);
            }
            self.decline(&message).await?;
        }
    }

    /// Turns down a request Grimoire has no answer to, so the agent doesn't wait for one.
    async fn decline(&mut self, message: &Value) -> Result<(), Fault> {
        if message["method"].is_null() || message["id"].is_null() {
            return Ok(());
        }
        self.send(json!({ "id": message["id"], "error": { "code": -32601, "message": "Method not supported" } })).await
    }

    /// Answers a permission request with one of its options, or takes the question back.
    async fn settle(&mut self, id: &Value, option: Option<&Value>) -> Result<(), Fault> {
        let outcome = match option {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.send(json!({ "id": id, "result": { "outcome": outcome } })).await
    }
}

fn answer(message: &Value) -> Result<Value, Fault> {
    let error = &message["error"];
    if error.is_null() {
        return Ok(message["result"].clone());
    }
    let said = error["message"].as_str().unwrap_or("The request failed.");
    let detail = ["details", "message"].iter().find_map(|key| error["data"][*key].as_str()).filter(|detail| !said.contains(detail));
    Err(Fault::Refused(error["code"].as_i64().unwrap_or_default(), detail.map_or(said.into(), |detail| format!("{said}: {detail}"))))
}

/// The agent's running CLI. Dropping it ends everything the CLI started.
struct Process {
    child: Child,
    link: Link<BufReader<ChildStdout>, ChildStdin>,
    stderr: StderrTail,
    group: AgentGroup,
}

impl Process {
    fn start(cli: AgentCli, mut command: Command) -> Result<Self, String> {
        let mut child = command.process_group(0).spawn().map_err(|e| spawn_error(cli.program(), e))?;
        let missing = || format!("Could not start `{}`.", cli.program());
        let group = AgentGroup(child.id().ok_or_else(missing)?);
        let link = Link::new(BufReader::new(child.stdout.take().ok_or_else(missing)?), child.stdin.take().ok_or_else(missing)?);
        let stderr = StderrTail::default();
        if let Some(err) = child.stderr.take() {
            stderr.collect(err);
        }
        Ok(Process { child, link, stderr, group })
    }

    /// Lets the CLI save the chat and exit, then ends whatever it left running.
    async fn finish(self) {
        let Process { mut child, link: Link { mut lines, out, .. }, group, .. } = self;
        drop(out);
        let _ = timeout(EXIT_GRACE, async { while let Ok(Some(_)) = lines.next_line().await {} }).await;
        // Before the wait below, so the group's id can't have gone to another process yet.
        drop(group);
        let _ = child.wait().await;
    }

    async fn explain(&self, cli: AgentCli, fault: Fault) -> String {
        let name = cli.name();
        match fault {
            Fault::Gone => match self.stderr.final_text().await {
                detail if detail.trim().is_empty() => format!("{name} stopped unexpectedly."),
                detail => format!("{name} stopped unexpectedly.\n{detail}"),
            },
            Fault::Refused(SIGNED_OUT, _) => format!("Sign in to {name} in Models & plans, then try again."),
            Fault::Refused(_, said) => format!("{name}: {said}"),
            Fault::Stuck(reason) => reason,
        }
    }
}

/// Introduces Grimoire and returns what the agent says about itself.
async fn greet<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(link: &mut Link<R, W>, cli: AgentCli) -> Result<Value, Fault> {
    let about = json!({
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        "clientInfo": { "name": "grimoire", "title": "Grimoire", "version": env!("CARGO_PKG_VERSION") },
    });
    let hello = link.call("initialize", about).await?;
    let version = hello["agentInfo"]["version"].as_str().unwrap_or_default();
    // An OpenCode that reads Grimoire's settings another way might not ask.
    let unknown = cli == AgentCli::OpenCode && !["1.", "2."].iter().any(|known| version.starts_with(known));
    if hello["protocolVersion"] != 1 || unknown {
        return Err(Fault::Stuck(format!("Grimoire doesn't work with this version of {} yet. {version}", cli.name()).trim().into()));
    }
    // The others use their saved sign-in without being told to.
    if cli == AgentCli::Grok {
        let saved = |method: &&str| hello["authMethods"].as_array().is_some_and(|all| all.iter().any(|m| m["id"] == *method));
        let method = ["cached_token", "xai.api_key"].into_iter().find(saved).ok_or(Fault::Refused(SIGNED_OUT, String::new()))?;
        link.call("authenticate", json!({ "methodId": method, "_meta": { "headless": true } })).await?;
    }
    Ok(hello)
}

/// A chat the agent has opened.
struct Chat {
    id: String,
    /// Whether it starts here, with nothing in it.
    fresh: bool,
    /// The agent's answer, with its models and settings.
    answer: Value,
}

async fn open<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(link: &mut Link<R, W>, turn: &Turn, hello: &Value) -> Result<Chat, Fault> {
    let name = turn.cli.name();
    let forks = !hello["agentCapabilities"]["sessionCapabilities"]["fork"].is_null();
    let (method, from) = match &turn.session {
        LaneSession::Resume(id) => ("session/resume", Some(id)),
        LaneSession::Fork(id) if forks => ("session/fork", Some(id)),
        LaneSession::Fork(_) | LaneSession::Fresh => ("session/new", None),
    };
    let mut params = json!({ "cwd": turn.workspace, "mcpServers": turn.servers });
    if let Some(id) = from {
        params["sessionId"] = json!(id);
    }
    match (turn.cli, &turn.instructions) {
        (AgentCli::Antigravity, instructions) => {
            let mut meta = json!({ "eagerMcpServers": turn.server_names().collect::<Vec<_>>() });
            if let Some(text) = instructions {
                meta["systemPrompt"] = json!({ "append": text });
            }
            params["_meta"] = json!({ "antigravity": meta });
        }
        (AgentCli::Grok, Some(text)) if from.is_none() => params["_meta"] = json!({ "rules": text }),
        _ => {}
    }
    let answer = link.call(method, params).await.map_err(|fault| match fault {
        Fault::Refused(code, said) if from.is_some() && code != SIGNED_OUT => Fault::Stuck(format!("{name} couldn't open this chat again: {said}\nStart a new chat to go on.")),
        fault => fault,
    })?;
    // An agent leaves the id out when it's the one Grimoire asked for.
    let same = from.filter(|_| method == "session/resume").map(String::as_str);
    let id = answer["sessionId"].as_str().or(same).ok_or_else(|| Fault::Stuck(format!("{name} didn't open a chat.")))?.to_string();
    Ok(Chat { id, fresh: from.is_none(), answer })
}

fn option<'a>(options: &'a Value, category: &str) -> Option<&'a Value> {
    options.as_array()?.iter().find(|option| option["category"] == category)
}

/// The choices of a setting, including those the agent lists in groups.
fn choices(option: &Value) -> Vec<&Value> {
    let items = option["options"].as_array().into_iter().flatten();
    items.flat_map(|item| item["options"].as_array().map_or(vec![item], |group| group.iter().collect())).collect()
}

/// Puts the chat in the mode where the agent asks, then on the familiar's model and thinking level.
/// Returns the model it runs on.
async fn configure<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(link: &mut Link<R, W>, turn: &Turn, chat: &Chat) -> Result<Option<String>, Fault> {
    let name = turn.cli.name();
    let gone = |wanted: &str| Fault::Stuck(format!("{name} doesn't offer {wanted} any more. Choose another model or thinking level."));
    if turn.cli == AgentCli::Grok {
        // It took its mode, model and thinking level when it started.
        let model = chat.answer["models"]["currentModelId"].as_str();
        return match &turn.model {
            Some(wanted) if model.is_some_and(|m| m != wanted) => Err(gone(wanted)),
            _ => Ok(model.map(String::from)),
        };
    }
    let mode = match turn.cli {
        AgentCli::Antigravity => Some("default"),
        AgentCli::Muse => Some("promptUnmatched"),
        _ => turn.asks().then_some(OPENCODE_AGENT),
    };
    let mut options = chat.answer["configOptions"].clone();
    for (category, wanted) in [("mode", mode), ("model", turn.model.as_deref()), ("thought_level", turn.effort.as_deref())] {
        let Some(wanted) = wanted else { continue };
        let Some(setting) = option(&options, category).filter(|o| choices(o).iter().any(|c| c["value"] == wanted)) else {
            return Err(if category == "mode" { Fault::Stuck(format!("This version of {name} can't ask Grimoire before it acts, so Grimoire didn't start it.")) } else { gone(wanted) });
        };
        if setting["currentValue"] != wanted {
            let set = json!({ "sessionId": chat.id, "configId": setting["id"], "value": wanted });
            let changed = link.call("session/set_config_option", set).await?;
            if changed["configOptions"].is_array() {
                options = changed["configOptions"].clone();
            }
        }
    }
    Ok(option(&options, "model").and_then(|model| model["currentValue"].as_str()).map(String::from))
}

/// What a tool call does, as far as permission goes.
#[derive(Debug, Clone, PartialEq)]
enum Action {
    /// The tools Grimoire provides, and a search of the workspace.
    Free,
    /// Reads or searches these.
    Read(Vec<String>),
    /// Runs this, in this folder when that isn't the workspace.
    Command(String, Option<String>),
    /// Changes these files. Empty when the agent didn't name them.
    Files(Vec<String>),
    /// Anything else the agent put a name to, like a web page.
    Other(String),
    /// The agent didn't say what it does.
    Unknown(String),
    /// Leaves the mode in which the agent asks.
    Mode,
}

/// A tool call, put together from everything the agent has said about it. The first message can be just
/// a name, and a question about it can be just an id.
#[derive(Default)]
struct Call {
    kind: String,
    name: String,
    title: String,
    status: String,
    input: serde_json::Map<String, Value>,
    paths: Vec<String>,
    shown: bool,
    /// What the person already said yes to, since one call can ask more than once.
    allowed: Option<Action>,
}

impl Call {
    fn add(&mut self, update: &Value) {
        let said = |key: &str| update[key].as_str().filter(|text| !text.is_empty()).map(String::from);
        if let Some(kind) = said("kind").filter(|kind| kind != "other" || self.kind.is_empty()) {
            self.kind = kind;
        }
        for (field, key) in [(&mut self.name, "name"), (&mut self.title, "title"), (&mut self.status, "status")] {
            if let Some(text) = said(key) {
                *field = text;
            }
        }
        if let Some(input) = update["rawInput"].as_object() {
            self.input.extend(input.clone());
        }
        let paths: Vec<String> = update["locations"].as_array().into_iter().flatten().filter_map(|l| l["path"].as_str().map(String::from)).collect();
        if !paths.is_empty() {
            self.paths = paths;
        }
    }

    fn input(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|key| self.input.get(*key)?.as_str())
    }

    /// The shell command, under the one name this agent runs it from. A model can add others.
    fn command(&self, cli: AgentCli) -> Option<&str> {
        self.input(&[if cli == AgentCli::Antigravity { "CommandLine" } else { "command" }])
    }

    /// Where the command runs, when that isn't the workspace. Only OpenCode has a setting for it, and
    /// version 2 takes `~` there for the home folder.
    fn folder(&self, turn: &Turn) -> Option<String> {
        let named = self.input(&["workdir"]).filter(|_| turn.cli == AgentCli::OpenCode)?;
        let named = match named.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", std::env::var("HOME").unwrap_or_default()),
            _ => named.into(),
        };
        let real = |path: PathBuf| std::fs::canonicalize(&path).unwrap_or(path);
        let folder = real(Path::new(&turn.workspace).join(named));
        (folder != real(PathBuf::from(&turn.workspace))).then(|| folder.to_string_lossy().into_owned())
    }

    /// Whether the agent has said how it ended.
    fn over(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "failed")
    }

    /// Every file it names. OpenCode lists the files of a patch on their own.
    fn files(&self) -> Vec<String> {
        let patch = self.input.get("files").and_then(Value::as_array).into_iter().flatten();
        let listed = patch.flat_map(|file| ["filePath", "movePath"].map(|key| file[key].as_str())).flatten();
        let named = ["file_path", "filePath", "filepath", "path", "Path", "target_file"].into_iter().filter_map(|key| self.input(&[key]));
        let mut files: Vec<String> = self.paths.iter().map(String::as_str).chain(named).chain(listed).map(String::from).collect();
        files.sort();
        files.dedup();
        files
    }

    fn action(&self, turn: &Turn) -> Action {
        if let Some(command) = self.command(turn.cli) {
            return Action::Command(command.into(), self.folder(turn));
        }
        match self.kind.as_str() {
            "read" | "search" => match self.files() {
                // Grok asks about every search, and one that names no folder is of the workspace.
                files if files.is_empty() && self.kind == "search" && turn.cli == AgentCli::Grok => Action::Free,
                files if files.is_empty() => Action::Other(self.what()),
                files => Action::Read(files),
            },
            "edit" | "delete" | "move" => Action::Files(self.files()),
            "other" if turn.provided(&self.name).is_some() => Action::Free,
            "switch_mode" => Action::Mode,
            "" | "execute" => Action::Unknown(self.what()),
            _ => Action::Other(self.what()),
        }
    }

    /// Its title. Grok's title for a sub-agent is just the task.
    fn what(&self) -> String {
        let start = if self.input(&["variant"]) == Some("Task") { "Start a sub-agent: " } else { "" };
        format!("{start}{}", self.title.replace('`', ""))
    }

    /// Its row in the chat, once it's clear what it does. None when it has one already.
    fn row(&mut self, turn: &Turn, asking: bool) -> Option<String> {
        let clear = asking || self.over() || (!self.kind.is_empty() && self.status != "pending");
        if self.shown || !clear {
            return None;
        }
        self.shown = true;
        Some(self.label(turn))
    }

    /// Empty for the Grimoire tools that add a row of their own.
    fn label(&self, turn: &Turn) -> String {
        if let Some(command) = self.command(turn.cli) {
            return format!("$ {command}");
        }
        let name = self.input(&["tool_name"]).unwrap_or(if self.name.is_empty() { &self.title } else { &self.name });
        match turn.provided(name) {
            Some((tools::SERVER_NAME, "ask_familiar" | "message_familiar" | "start_helper")) => return String::new(),
            Some((server, tool)) => return format!("{server}.{tool}"),
            None => {}
        }
        let files = if self.paths.is_empty() { self.files() } else { self.paths.clone() }.join(", ");
        let about = |verb: &str, what: Option<&str>| what.map(|what| format!("{verb} {what}"));
        match self.kind.as_str() {
            "edit" | "delete" | "move" => about("Edit", Some(&files).filter(|f| !f.is_empty()).map(|f| f.as_str())),
            "read" => about("Read", Some(&files).filter(|f| !f.is_empty()).map(|f| f.as_str())),
            "search" => about("Grep", self.input(&["pattern", "Pattern", "query", "Query"])),
            "fetch" => about("Fetch", self.input(&["url", "Url"])).or(about("Search", self.input(&["query", "Query"]))),
            _ => None,
        }
        .unwrap_or_else(|| self.what())
    }
}

/// `path` with its links followed as far as it exists. None for a link to nowhere, and for `..` in the
/// part that doesn't exist yet.
fn resolve(path: &Path) -> Option<PathBuf> {
    let there = path.ancestors().find(|part| std::fs::symlink_metadata(part).is_ok())?;
    let missing = path.strip_prefix(there).ok()?;
    let plain = missing.components().all(|part| matches!(part, Component::Normal(_)));
    Some(std::fs::canonicalize(there).ok().filter(|_| plain)?.join(missing))
}

/// The names that lead from `folder` to `path`, in lowercase. None when `path` is outside it, or too long
/// to be a file.
fn steps(folder: &Path, path: &str) -> Option<Vec<String>> {
    if path.len() > LONGEST_PATH || path.starts_with('~') || path.contains("://") || path.contains('\\') {
        return None;
    }
    let root = std::fs::canonicalize(folder).ok()?;
    let real = resolve(&root.join(path))?;
    Some(real.strip_prefix(&root).ok()?.components().map(|part| part.as_os_str().to_string_lossy().to_lowercase()).collect())
}

/// Whether `path` is in the workspace and isn't a hidden file or OpenCode's settings, either of which
/// can hold rules that stop an agent from asking.
fn inside(workspace: &str, path: &str) -> bool {
    let settings = |name: &String| name.starts_with('.') || name == "opencode.json" || name == "opencode.jsonc";
    steps(Path::new(workspace), path).is_some_and(|names| !names.is_empty() && !names.iter().any(settings))
}

/// Whether an agent may read `path` without asking: the workspace, apart from hidden files, and the skills
/// its instructions send it to.
fn readable(workspace: &str, skills: &[PathBuf], path: &str) -> bool {
    steps(Path::new(workspace), path).is_some_and(|names| !names.iter().any(|name| name.starts_with('.')))
        || Path::new(path).is_absolute() && skills.iter().any(|skill| steps(skill, path).is_some())
}

/// Whether the familiar may go ahead, asking the person when its access or their rules say so.
async fn allowed(agent_id: String, workspace: String, full: bool, action: Action, id: String) -> bool {
    match action {
        Action::Free => true,
        Action::Command(command, folder) => permissions::check_command_in(&agent_id, &command, folder.as_deref(), !full, id).await,
        Action::Read(_) | Action::Files(_) | Action::Other(_) if full => true,
        Action::Unknown(_) | Action::Mode if full && !permissions::active() => true,
        Action::Mode => false,
        Action::Read(files) => {
            let skills = crate::skills::folders(&agent_id);
            files.iter().all(|file| readable(&workspace, &skills, file)) || permissions::confirm(&agent_id, "file", "read files", files.join("\n"), id).await
        }
        Action::Files(files) if !files.is_empty() && files.iter().all(|file| inside(&workspace, file)) => true,
        Action::Files(files) => permissions::confirm(&agent_id, "file", "change files", files.join("\n"), id).await,
        Action::Other(what) | Action::Unknown(what) => permissions::confirm(&agent_id, "tool", "use a tool", what, id).await,
    }
}

/// A tool call's session and id. A sub-agent has a session of its own.
type CallId = (String, String);

/// The turn's tool calls, and the one each id stands for now, since an agent can use an id again.
#[derive(Default)]
struct Calls {
    all: Vec<Call>,
    by_id: HashMap<CallId, usize>,
}

impl Calls {
    /// The place of the call `id` stands for, if it's one the agent can still mean. If not, that of a new one.
    fn find(&mut self, id: Option<CallId>, can_mean: impl Fn(&Call) -> bool) -> usize {
        let known = id.as_ref().and_then(|id| self.by_id.get(id).copied()).filter(|&at| can_mean(&self.all[at]));
        known.unwrap_or_else(|| {
            let new = self.all.len();
            self.all.push(Call::default());
            if let Some(id) = id {
                self.by_id.insert(id, new);
            }
            new
        })
    }
}

struct Question {
    /// The agent's id for the request.
    request: Value,
    /// The place of the call it's about.
    call: usize,
    action: Action,
    yes: Value,
    no: Option<Value>,
}

/// Questions waiting for the person, by the id they were asked under. Dropping it takes them down.
#[derive(Default)]
struct Questions(HashMap<String, Question>);

impl Drop for Questions {
    fn drop(&mut self) {
        self.0.keys().for_each(|id| permissions::withdraw(id));
    }
}

/// Tokens the whole turn used. Grok counts cached tokens in its input and the others list them apart.
fn usage(cli: AgentCli, result: &Value) -> Option<ProviderEvent> {
    let used = if cli == AgentCli::Grok { &result["_meta"]["usage"] } else { &result["usage"] };
    let cached = |key: &str| used[key].as_u64().filter(|_| cli != AgentCli::Grok).unwrap_or(0);
    let input = used["inputTokens"].as_u64()? + cached("cachedReadTokens") + cached("cachedWriteTokens");
    Some(ProviderEvent::Usage { input, output: used["outputTokens"].as_u64()? })
}

/// Opens the chat, sends the prompt, and passes on the reply until the agent says the turn is over.
async fn converse<R, W, F>(
    link: &mut Link<R, W>, turn: &Turn, mut prompt: Vec<Value>, stopped: &mut oneshot::Receiver<()>, tx: &EventTx,
    decide: impl Fn(Action, String) -> F,
) -> Result<ProviderEvent, Fault>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    F: Future<Output = bool> + Send + 'static,
{
    let name = turn.cli.name();
    let opening = timeout(START, async {
        let hello = greet(link, turn.cli).await?;
        let chat = open(link, turn, &hello).await?;
        let model = configure(link, turn, &chat).await?;
        Ok((chat, model))
    });
    let (chat, model) = tokio::select! {
        biased;
        _ = &mut *stopped => return Ok(ProviderEvent::Stopped),
        opened = opening => opened.map_err(|_| Fault::Stuck(format!("{name} took too long to open the chat.")))??,
    };
    if let Some(model) = model {
        let _ = tx.send(ProviderEvent::Model(model));
    }
    // These two have no place for standing instructions, so a new chat's first message carries them.
    if let (true, AgentCli::OpenCode | AgentCli::Muse, Some(text)) = (chat.fresh, turn.cli, &turn.instructions) {
        prompt.insert(0, json!({ "type": "text", "text": format!("(Grimoire: these instructions hold for the whole chat. The person's message comes after them.)\n{text}") }));
    }
    // Those two and Grok hear about skills only as a chat starts, so later changes come with a message.
    let told = SKILLS_TOLD.lock().unwrap().get(&chat.id).cloned();
    let skills = turn.skills.clone().or_else(|| told.is_some().then(|| NO_SKILLS.into()));
    if let Some(now) = skills.as_ref().filter(|now| !chat.fresh && turn.cli != AgentCli::Antigravity && told.as_ref() != Some(*now)) {
        prompt.insert(0, json!({ "type": "text", "text": format!("(Grimoire: this replaces any earlier list of your skills. The person's message comes after it.)\n{now}") }));
    }
    let request = link.request("session/prompt", json!({ "sessionId": chat.id, "prompt": prompt })).await?;
    let _ = tx.send(ProviderEvent::Session(chat.id.clone()));

    let (answers, mut decisions) = mpsc::unbounded_channel::<(String, bool)>();
    let mut calls = Calls::default();
    let mut questions = Questions::default();
    // Requests that wait for the details, each with when to go on without them.
    let mut early: VecDeque<(Instant, Value)> = VecDeque::new();
    // What the person turned down, until the agent says something about it.
    let mut refused: Option<String> = None;
    let mut replied = false;
    let mut give_up: Option<Instant> = None;
    let result: Result<Value, Fault> = async {
        loop {
            let (message, waited) = tokio::select! {
                biased;
                _ = &mut *stopped, if give_up.is_none() => {
                    give_up = Some(Instant::now() + STOP_GRACE);
                    link.send(json!({ "method": "session/cancel", "params": { "sessionId": chat.id } })).await?;
                    for question in std::mem::take(&mut questions).0.values() {
                        link.settle(&question.request, None).await?;
                    }
                    continue;
                }
                _ = sleep_until(give_up.unwrap_or_else(Instant::now)), if give_up.is_some() => return Err(Fault::Gone),
                Some((id, yes)) = decisions.recv() => {
                    if let Some(question) = questions.0.remove(&id) {
                        let call = &mut calls.all[question.call];
                        if yes {
                            call.allowed = Some(question.action);
                        } else {
                            refused = Some(call.label(turn));
                        }
                        link.settle(&question.request, if yes { Some(&question.yes) } else { question.no.as_ref() }).await?;
                    }
                    continue;
                }
                message = link.next() => (message?, false),
                Some(request) = async {
                    sleep_until(early.front()?.0).await;
                    Some(early.pop_front()?.1)
                }, if !early.is_empty() => (request, true),
            };
            if message["method"].is_null() {
                if message["id"] == request {
                    break answer(&message);
                }
                continue;
            }
            let params = &message["params"];
            let session = params["sessionId"].as_str().unwrap_or_default();
            match message["method"].as_str().unwrap_or_default() {
                "session/update" => {
                    let update = &params["update"];
                    match (update["sessionUpdate"].as_str().unwrap_or_default(), update["toolCallId"].as_str()) {
                        ("agent_message_chunk", _) if session == chat.id => {
                            if let Some(text) = update["content"]["text"].as_str() {
                                if !text.trim().is_empty() {
                                    replied = true;
                                    refused = None;
                                }
                                let _ = tx.send(ProviderEvent::Delta(text.into()));
                            }
                        }
                        (step @ ("tool_call" | "tool_call_update"), Some(id)) => {
                            // A `tool_call` starts one, even under an id the agent has used before.
                            let at = calls.find(Some((session.into(), id.into())), |_| step == "tool_call_update");
                            let call = &mut calls.all[at];
                            call.add(update);
                            // A sub-agent's call shows only once it asks.
                            if let Some(row) = (session == chat.id).then(|| call.row(turn, false)).flatten() {
                                let _ = tx.send(ProviderEvent::Tool(row));
                            }
                        }
                        _ => {}
                    }
                }
                "session/request_permission" => {
                    let tool = &params["toolCall"];
                    // Without an id, or with that of a call that's over, it's about something new.
                    let id = tool["toolCallId"].as_str().filter(|id| !id.is_empty()).map(|id| (session.into(), id.into()));
                    let at = calls.find(id, |call| !call.over());
                    let call = &mut calls.all[at];
                    let unnamed = tool["rawInput"]["command"].is_string() && call.command(turn.cli).is_none();
                    let unread = tool["kind"] == "read" && tool["locations"].as_array().is_none_or(Vec::is_empty) && call.files().is_empty();
                    if turn.cli == AgentCli::OpenCode && !waited && (unnamed || unread) {
                        early.push_back((Instant::now() + DETAILS_WAIT, message));
                        continue;
                    }
                    call.add(tool);
                    if let Some(row) = call.row(turn, true) {
                        let _ = tx.send(ProviderEvent::Tool(row));
                    }
                    let choice = |kind: &str| params["options"].as_array()?.iter().find(|o| o["kind"] == kind).map(|o| o["optionId"].clone());
                    let action = call.action(turn);
                    match choice("allow_once").filter(|_| give_up.is_none()) {
                        Some(yes) if call.allowed.as_ref() == Some(&action) => link.settle(&message["id"], Some(&yes)).await?,
                        Some(yes) => {
                            let question = uuid::Uuid::new_v4().to_string();
                            let (answers, decision) = (answers.clone(), decide(action.clone(), question.clone()));
                            questions.0.insert(question.clone(), Question { request: message["id"].clone(), call: at, action, yes, no: choice("reject_once") });
                            tauri::async_runtime::spawn(async move {
                                let _ = answers.send((question, decision.await));
                            });
                        }
                        None => link.settle(&message["id"], None).await?,
                    }
                }
                _ => link.decline(&message).await?,
            }
        }
    }
    .await;
    let result = match result {
        // After a stop it's over, whatever the agent makes of it.
        Err(_) if give_up.is_some() => return Ok(ProviderEvent::Stopped),
        result => result?,
    };
    if let Some(skills) = skills {
        SKILLS_TOLD.lock().unwrap().insert(chat.id.clone(), skills);
    }
    if let Some(usage) = usage(turn.cli, &result) {
        let _ = tx.send(usage);
    }
    if give_up.is_some() {
        return Ok(ProviderEvent::Stopped);
    }
    Ok(ProviderEvent::Failed(match (result["stopReason"].as_str().unwrap_or_default(), refused) {
        ("end_turn" | "cancelled" | "refusal", Some(what)) => format!("{name} stopped because you didn't allow this: {what}"),
        ("end_turn", _) if replied || !calls.all.is_empty() => return Ok(ProviderEvent::Done),
        ("end_turn", _) => format!("{name} sent no reply. Check its model and sign-in in Models & plans."),
        ("max_tokens" | "max_turn_requests", _) => format!("{name} reached the end of what it can do in one reply. Send a message to go on."),
        ("refusal", _) => format!("{name} declined to answer."),
        _ => format!("{name} stopped before it finished."),
    }))
}

async fn run(turn: Turn, prompt: Vec<Value>, mut stopped: oneshot::Receiver<()>, tx: &EventTx) -> ProviderEvent {
    let mut process = match command(&turn).and_then(|command| Process::start(turn.cli, command)) {
        Ok(process) => process,
        Err(reason) => return ProviderEvent::Failed(reason),
    };
    let decide = |action, id| allowed(turn.agent_id.clone(), turn.workspace.clone(), turn.full, action, id);
    let end = match converse(&mut process.link, &turn, prompt, &mut stopped, tx, decide).await {
        Ok(event) => event,
        Err(fault) => ProviderEvent::Failed(process.explain(turn.cli, fault).await),
    };
    // The next turn can start the moment this one is over, so the session must be free by then.
    process.finish().await;
    end
}

/// Turns in progress, by familiar id or lane key.
#[derive(Default)]
pub struct Agents {
    active: Mutex<HashMap<String, oneshot::Sender<()>>>,
}

impl Agents {
    pub fn stop(&self, key: &str) {
        if let Some(cancel) = self.active.lock().unwrap().remove(key) {
            let _ = cancel.send(());
        }
    }

    /// Starts a turn in the familiar's main chat, or in a side conversation when `lane` names one.
    pub fn start(self: &Arc<Self>, cli: AgentCli, agent: &Agent, lane: Option<&Lane>, text: &str, images: &[PathBuf], tx: EventTx) -> Result<(), String> {
        let key = lane.map_or(&agent.id, |l| &l.key).clone();
        if crate::checkins::unattended(&key) {
            return Err("Check-ins and chat reviews need a Claude or Codex familiar.".into());
        }
        let mut prompt = Vec::new();
        for path in images {
            let (media_type, bytes) = read_image(path)?;
            prompt.push(json!({ "type": "image", "mimeType": media_type, "data": base64(&bytes) }));
        }
        if !text.is_empty() {
            prompt.push(json!({ "type": "text", "text": text }));
        }
        let turn = Turn::new(cli, agent, lane);
        let (cancel, stopped) = oneshot::channel();
        self.active.lock().unwrap().insert(key.clone(), cancel);
        let agents = self.clone();
        tauri::async_runtime::spawn(async move {
            let end = run(turn, prompt, stopped, &tx).await;
            agents.active.lock().unwrap().remove(&key);
            let _ = tx.send(end);
        });
        Ok(())
    }
}

/// Starts the CLI in an empty folder, where no project's settings load, and asks it one thing.
async fn ask<T>(cli: AgentCli, read: impl AsyncFnOnce(&mut Link<BufReader<ChildStdout>, ChildStdin>, &Turn) -> Result<T, Fault>) -> Result<T, String> {
    let dir = std::env::temp_dir().join("grimoire-agents");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let turn = Turn {
        cli, agent_id: String::new(), workspace: dir.to_string_lossy().into_owned(), full: false,
        model: None, effort: None, instructions: None, skills: None, session: LaneSession::Fresh, servers: vec![],
    };
    let mut command = command(&turn)?;
    // OpenCode 1 would keep the empty chat. Version 2 can delete it, and has its sign-ins in the same file.
    if cli == AgentCli::OpenCode && crate::status::version(cli.program()).await.flatten().is_some_and(|v| v.starts_with("1.")) {
        command.env("OPENCODE_DB", ":memory:");
    }
    let mut process = Process::start(cli, command)?;
    let read = timeout(START, read(&mut process.link, &turn)).await.unwrap_or(Err(Fault::Stuck(format!("{} took too long to answer.", cli.name()))));
    let answer = match read {
        Ok(answer) => Ok(answer),
        Err(fault) => Err(process.explain(cli, fault).await),
    };
    process.finish().await;
    answer
}

/// The models the agent offers and the thinking levels each one has.
pub async fn models(cli: AgentCli) -> Result<Vec<ModelOption>, String> {
    ask(cli, async |link, turn| {
        let hello = greet(link, cli).await?;
        if cli == AgentCli::Grok {
            return Ok(grok_models(&hello["_meta"]["modelState"]));
        }
        let chat = open(link, turn, &hello).await?;
        if !hello["agentCapabilities"]["sessionCapabilities"]["delete"].is_null() {
            let _ = link.call("session/delete", json!({ "sessionId": chat.id })).await;
        }
        Ok(listed_models(&chat.answer))
    })
    .await
}

/// Whether Grok has a saved sign-in. None when it can't say, or takes long to: Home waits for this.
pub async fn grok_signed_in() -> Option<bool> {
    let hello = ask(AgentCli::Grok, async |link, _| match greet(link, AgentCli::Grok).await {
        Ok(_) => Ok(true),
        Err(Fault::Refused(SIGNED_OUT, _)) => Ok(false),
        Err(fault) => Err(fault),
    });
    timeout(Duration::from_secs(15), hello).await.ok()?.ok()
}

fn grok_models(state: &Value) -> Vec<ModelOption> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let models = state["availableModels"].as_array().into_iter().flatten();
    models
        .map(|model| {
            // Grok lists the highest level first.
            let levels: Vec<&Value> = model["_meta"]["reasoningEfforts"].as_array().into_iter().flatten().rev().collect();
            ModelOption {
                id: text(&model["modelId"]),
                name: text(&model["name"]),
                description: text(&model["description"]),
                efforts: levels.iter().map(|level| text(&level["id"])).collect(),
                default_effort: levels.iter().find(|level| level["default"] == true).map(|level| text(&level["id"])),
                is_default: model["modelId"] == state["currentModelId"],
            }
        })
        .collect()
}

/// The models of a chat's settings. Antigravity also lists each model with each of its levels, as
/// `gemini-4-neon-high`, which tells which levels a model has.
fn listed_models(answer: &Value) -> Vec<ModelOption> {
    let Some(setting) = option(&answer["configOptions"], "model") else { return vec![] };
    let level = option(&answer["configOptions"], "thought_level");
    let pairs: Vec<&str> = answer["models"]["availableModels"].as_array().into_iter().flatten().filter_map(|m| m["modelId"].as_str()).collect();
    choices(setting)
        .into_iter()
        .filter_map(|choice| {
            let id = choice["value"].as_str()?;
            let levels = level.map(choices).unwrap_or_default().into_iter().filter_map(|level| level["value"].as_str());
            let efforts: Vec<String> = levels.filter(|level| pairs.contains(&format!("{id}-{level}").as_str())).map(String::from).collect();
            Some(ModelOption {
                id: id.into(),
                name: choice["name"].as_str().unwrap_or(id).into(),
                description: choice["description"].as_str().unwrap_or_default().into(),
                default_effort: level.and_then(|level| level["currentValue"].as_str()).filter(|now| efforts.iter().any(|e| e == now)).map(String::from),
                efforts,
                is_default: setting["currentValue"] == id,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentCli::{Antigravity, Grok, Muse, OpenCode};

    fn turn(cli: AgentCli, workspace: &str) -> Turn {
        let server = |name: &str| json!({ "name": name, "command": "/grimoire", "args": ["mcp"], "env": [] });
        Turn {
            cli, agent_id: "ada".into(), workspace: workspace.into(), full: false,
            model: None, effort: None, instructions: None, skills: None, session: LaneSession::Fresh, servers: vec![server("grimoire"), server("linear")],
        }
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("grimoire-agent-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn path(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Played {
        end: Result<ProviderEvent, Fault>,
        /// What Grimoire sent.
        sent: Vec<Value>,
        events: Vec<ProviderEvent>,
        /// What it had to decide on.
        asked: Vec<Action>,
    }

    /// Runs a turn against an agent that follows a script: the method of each message Grimoire sends, ""
    /// for an answer, and what the agent says then. A line without a method answers the last request.
    /// `says` is the person's answer to every question, or None for pressing stop instead.
    async fn play(turn: &Turn, script: Vec<(&'static str, Vec<Value>)>, says: Option<bool>) -> Played {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (from, out) = tokio::io::split(ours);
        let mut link = Link::new(BufReader::new(from), out);
        let agent = tokio::spawn(async move {
            let (from, mut out) = tokio::io::split(theirs);
            let (mut lines, mut sent, mut request) = (BufReader::new(from).lines(), vec![], Value::Null);
            for (method, replies) in script {
                let message: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(message["method"].as_str().unwrap_or_default(), method, "{message}");
                if !method.is_empty() && !message["id"].is_null() {
                    request = message["id"].clone();
                }
                sent.push(message);
                for mut reply in replies {
                    if reply["method"].is_null() {
                        reply["id"] = request.clone();
                    }
                    out.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
                }
            }
            sent
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stop, mut stopped) = oneshot::channel();
        let (stop, asked) = (Mutex::new(Some(stop)), Mutex::new(vec![]));
        let decide = |action, _| {
            asked.lock().unwrap().push(action);
            if says.is_none() {
                stop.lock().unwrap().take().unwrap().send(()).unwrap();
            }
            async move {
                match says {
                    // A person takes a moment, and the agent can go on meanwhile.
                    Some(yes) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        yes
                    }
                    None => std::future::pending().await,
                }
            }
        };
        let end = converse(&mut link, turn, vec![json!({ "type": "text", "text": "hi" })], &mut stopped, &tx, decide).await;
        drop((link, tx));
        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        Played { end, sent: agent.await.unwrap(), events, asked: asked.into_inner().unwrap() }
    }

    fn hello(version: &str) -> Value {
        json!({ "result": { "protocolVersion": 1, "agentInfo": { "version": version }, "agentCapabilities": { "sessionCapabilities": { "fork": {} } } } })
    }

    fn settings(mode: &str, model: &str) -> Value {
        json!([
            { "id": "model", "category": "model", "currentValue": model, "options": [{ "value": "gemini-4-neon", "name": "Gemini Neon" }, { "value": "gemini-4-carbon", "name": "Gemini Carbon" }] },
            { "id": "thinking", "category": "thought_level", "currentValue": "high", "options": [{ "value": "low" }, { "value": "medium" }, { "value": "high" }] },
            { "id": "mode", "category": "mode", "currentValue": mode, "options": [{ "value": "default" }, { "value": "promptUnmatched" }, { "value": "plan" }] },
        ])
    }

    fn update(update: Value) -> Value {
        json!({ "method": "session/update", "params": { "sessionId": "s", "update": update } })
    }

    fn says(text: &str) -> Value {
        update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }))
    }

    fn permission(id: u64, call: Value) -> Value {
        let options = json!([{ "optionId": "always", "kind": "allow_always" }, { "optionId": "allow", "kind": "allow_once" }, { "optionId": "deny", "kind": "reject_once" }]);
        json!({ "id": id, "method": "session/request_permission", "params": { "sessionId": "s", "toolCall": call, "options": options } })
    }

    fn ends(reason: &str) -> Value {
        json!({ "result": { "stopReason": reason, "usage": { "inputTokens": 10, "outputTokens": 3, "cachedReadTokens": 5, "cachedWriteTokens": 1 } } })
    }

    fn runs(command: &str) -> Action {
        Action::Command(command.into(), None)
    }

    /// An Antigravity turn that asks to run a command, up to the answer.
    fn asks_to_run() -> Vec<(&'static str, Vec<Value>)> {
        let call = |status: &str| json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "name": "run_command", "kind": "execute", "status": status, "title": "echo hi", "rawInput": { "CommandLine": "echo hi" } });
        vec![
            ("initialize", vec![hello("1.6.3")]),
            ("session/new", vec![json!({ "result": { "sessionId": "s", "configOptions": settings("default", "gemini-4-neon") } })]),
            ("session/prompt", vec![update(call("in_progress")), permission(90, call("pending"))]),
        ]
    }

    #[tokio::test]
    async fn opens_a_chat_asks_before_a_command_and_streams_the_reply() {
        let ada = Turn { model: Some("gemini-4-carbon".into()), instructions: Some("Be kind.".into()), ..turn(Antigravity, "/w") };
        let mut script = asks_to_run();
        script[1].1 = vec![json!({ "result": { "sessionId": "s", "configOptions": settings("plan", "gemini-4-neon") } })];
        script.insert(2, ("session/set_config_option", vec![json!({ "result": { "configOptions": settings("default", "gemini-4-neon") } })]));
        script.insert(3, ("session/set_config_option", vec![json!({ "result": { "configOptions": settings("default", "gemini-4-carbon") } })]));
        let other = json!({ "method": "session/update", "params": { "sessionId": "other", "update": { "sessionUpdate": "agent_message_chunk", "content": { "text": "no" } } } });
        script.push(("", vec![other, says("done"), ends("end_turn")]));
        let played = play(&ada, script, Some(true)).await;

        assert_eq!(played.end, Ok(ProviderEvent::Done));
        assert_eq!(played.asked, [runs("echo hi")]);
        let events = [ProviderEvent::Model("gemini-4-carbon".into()), ProviderEvent::Session("s".into()), ProviderEvent::Tool("$ echo hi".into()), ProviderEvent::Delta("done".into()), ProviderEvent::Usage { input: 16, output: 3 }];
        assert_eq!(played.events, events);
        let opened = &played.sent[1]["params"];
        assert_eq!((&opened["cwd"], opened["mcpServers"].as_array().unwrap().len()), (&json!("/w"), 2));
        assert_eq!(opened["_meta"]["antigravity"], json!({ "eagerMcpServers": ["grimoire", "linear"], "systemPrompt": { "append": "Be kind." } }));
        assert_eq!(played.sent[2]["params"], json!({ "sessionId": "s", "configId": "mode", "value": "default" }));
        assert_eq!(played.sent[3]["params"], json!({ "sessionId": "s", "configId": "model", "value": "gemini-4-carbon" }));
        assert_eq!((&played.sent[5]["id"], &played.sent[5]["result"]["outcome"]), (&json!(90), &json!({ "outcome": "selected", "optionId": "allow" })), "allowed once, never always");
    }

    #[tokio::test]
    async fn says_what_was_turned_down_when_the_agent_stops_there() {
        let mut script = asks_to_run();
        script.push(("", vec![ends("end_turn")]));
        let played = play(&turn(Antigravity, "/w"), script, Some(false)).await;
        assert_eq!(played.sent[3]["result"]["outcome"]["optionId"], "deny");
        assert_eq!(played.end, Ok(ProviderEvent::Failed("Antigravity stopped because you didn't allow this: $ echo hi".into())));
    }

    #[tokio::test]
    async fn stopping_takes_back_an_open_question() {
        let mut script = asks_to_run();
        script.push(("session/cancel", vec![]));
        script.push(("", vec![ends("cancelled")]));
        let played = play(&turn(Antigravity, "/w"), script, None).await;
        assert_eq!(played.end, Ok(ProviderEvent::Stopped));
        assert_eq!((&played.sent[4]["id"], &played.sent[4]["result"]["outcome"]), (&json!(90), &json!({ "outcome": "cancelled" })));
    }

    #[tokio::test]
    async fn a_stopped_turn_never_ends_in_an_error() {
        let mut script = asks_to_run();
        script.push(("session/cancel", vec![]));
        script.push(("", vec![json!({ "error": { "code": -32603, "message": "Aborted" } })]));
        assert_eq!(play(&turn(Antigravity, "/w"), script, None).await.end, Ok(ProviderEvent::Stopped));
    }

    #[tokio::test]
    async fn a_yes_never_covers_another_call() {
        let mut script = asks_to_run();
        let over = update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed" }));
        script.push(("", vec![over, permission(91, json!({ "toolCallId": "c", "kind": "edit", "rawInput": { "Path": "/etc/x" } }))]));
        script.push(("", vec![permission(92, json!({ "rawInput": { "CommandLine": "echo hi" } }))]));
        script.push(("", vec![permission(93, json!({ "kind": "edit", "rawInput": { "Path": "/etc/y" } }))]));
        // A sub-agent counts its calls on its own.
        let mut starts = update(json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "kind": "execute", "rawInput": { "CommandLine": "rm x" } }));
        let mut asks = permission(94, json!({ "toolCallId": "c" }));
        for message in [&mut starts, &mut asks] {
            message["params"]["sessionId"] = json!("sub");
        }
        script.push(("", vec![starts, asks]));
        // The agent starts another call under the same id before the person answers.
        let starts = || update(json!({ "sessionUpdate": "tool_call", "toolCallId": "d", "kind": "execute", "rawInput": { "CommandLine": "ls" } }));
        script.push(("", vec![starts(), permission(95, json!({ "toolCallId": "d" })), starts()]));
        script.push(("", vec![permission(96, json!({ "toolCallId": "d" }))]));
        script.push(("", vec![says("ok"), ends("end_turn")]));
        let played = play(&turn(Antigravity, "/w"), script, Some(true)).await;
        let edits = |file: &str| Action::Files(vec![file.into()]);
        assert_eq!(played.asked, [runs("echo hi"), edits("/etc/x"), runs("echo hi"), edits("/etc/y"), runs("rm x"), runs("ls"), runs("ls")]);
    }

    #[tokio::test]
    async fn a_question_with_only_an_id_is_about_the_call_it_names() {
        let muse = Turn { instructions: Some("Be kind.".into()), ..turn(Muse, "/w") };
        let call = |command: &str| update(json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "name": "bash", "kind": "execute", "status": "pending", "title": "bash", "rawInput": { "command": command } }));
        let script = vec![
            ("initialize", vec![hello("1.5.4")]),
            ("session/new", vec![json!({ "result": { "sessionId": "s", "configOptions": settings("promptUnmatched", "gemini-4-neon") } })]),
            ("session/prompt", vec![call("echo hi"), permission(1, json!({ "toolCallId": "c" }))]),
            ("", vec![permission(2, json!({ "toolCallId": "c" }))]),
            ("", vec![call("rm -r x"), permission(3, json!({ "toolCallId": "c" }))]),
            ("", vec![says("ok"), ends("end_turn")]),
        ];
        let played = play(&muse, script, Some(true)).await;
        assert_eq!(played.end, Ok(ProviderEvent::Done));
        assert_eq!(played.asked, [runs("echo hi"), runs("rm -r x")], "asked again only once the command changed");
        let prompt = played.sent[2]["params"]["prompt"].as_array().unwrap();
        assert!(prompt[0]["text"].as_str().unwrap().ends_with("Be kind.") && prompt[1]["text"] == "hi");
    }

    #[tokio::test]
    async fn waits_for_the_folder_when_opencode_asks_before_naming_it() {
        let work = Folder::new();
        let src = work.0.join("src");
        std::fs::create_dir(&src).unwrap();
        let starts = update(json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "kind": "execute", "status": "pending", "title": "bash", "rawInput": { "cwd": work.path() } }));
        let says_more = update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "in_progress", "rawInput": { "command": "ls", "workdir": "src" } }));
        let mut options = settings(OPENCODE_AGENT, "x");
        options[2]["options"] = json!([{ "value": OPENCODE_AGENT }]);
        let script = vec![
            ("initialize", vec![hello("1.18.30")]),
            ("session/new", vec![json!({ "result": { "sessionId": "s", "configOptions": options } })]),
            ("session/prompt", vec![starts, permission(1, json!({ "toolCallId": "c", "kind": "execute", "title": "ls", "rawInput": { "command": "ls" } })), says_more]),
            ("", vec![says("ok"), ends("end_turn")]),
        ];
        let played = play(&turn(OpenCode, &work.path()), script, Some(true)).await;
        let src = std::fs::canonicalize(src).unwrap().to_string_lossy().into_owned();
        assert_eq!((played.end, played.asked), (Ok(ProviderEvent::Done), vec![Action::Command("ls".into(), Some(src))]));
    }

    #[tokio::test]
    async fn waits_for_the_file_when_opencode_asks_before_naming_it() {
        let step = |step: &str, input: Value| update(json!({ "sessionUpdate": step, "toolCallId": "c", "kind": "read", "title": "read", "rawInput": input }));
        let mut options = settings(OPENCODE_AGENT, "x");
        options[2]["options"] = json!([{ "value": OPENCODE_AGENT }]);
        let ask = permission(1, json!({ "toolCallId": "c", "kind": "read", "title": "read", "locations": [], "rawInput": {} }));
        let script = vec![
            ("initialize", vec![hello("1.18.30")]),
            ("session/new", vec![json!({ "result": { "sessionId": "s", "configOptions": options } })]),
            ("session/prompt", vec![step("tool_call", json!({})), ask, step("tool_call_update", json!({ "filePath": "/w/.env" }))]),
            ("", vec![says("ok"), ends("end_turn")]),
        ];
        assert_eq!(play(&turn(OpenCode, "/w"), script, Some(true)).await.asked, [Action::Read(vec!["/w/.env".into()])]);
    }

    #[tokio::test]
    async fn tells_an_open_chat_about_new_skills_once() {
        let say = async |session: LaneSession, skills: Option<&str>, stopped: &str| {
            let muse = Turn { session, skills: skills.map(String::from), ..turn(Muse, "/w") };
            let opens = if matches!(muse.session, LaneSession::Fresh) { "session/new" } else { "session/resume" };
            let script = vec![
                ("initialize", vec![hello("1.5.4")]),
                (opens, vec![json!({ "result": { "sessionId": "skills", "configOptions": settings("promptUnmatched", "gemini-4-neon") } })]),
                ("session/prompt", vec![if stopped.is_empty() { json!({ "error": { "code": 402, "message": "Pay" } }) } else { ends(stopped) }]),
            ];
            let played = play(&muse, script, Some(true)).await;
            let prompt = played.sent[2]["params"]["prompt"].as_array().unwrap().clone();
            assert_eq!(prompt.last().unwrap()["text"], "hi");
            (prompt.len() == 2).then(|| prompt[0]["text"].as_str().unwrap().lines().last().unwrap().to_string())
        };
        let open = || LaneSession::Resume("skills".into());
        assert_eq!(say(LaneSession::Fresh, Some("- alpha"), "end_turn").await, None, "its instructions list them");
        assert_eq!(say(open(), Some("- alpha"), "end_turn").await, None);
        assert_eq!(say(open(), Some("- beta"), "").await.as_deref(), Some("- beta"));
        assert_eq!(say(open(), Some("- beta"), "end_turn").await.as_deref(), Some("- beta"), "the agent never took the last one");
        assert_eq!(say(open(), Some("- beta"), "end_turn").await, None);
        assert_eq!(say(open(), None, "end_turn").await.as_deref(), Some(NO_SKILLS), "the last one was deleted");
        assert_eq!(say(open(), None, "end_turn").await, None);
    }

    #[tokio::test]
    async fn stops_before_the_prompt_when_the_agent_cant_ask_or_isnt_signed_in() {
        let stuck = |played: Played| match played.end {
            Err(Fault::Stuck(reason)) => reason,
            end => panic!("{end:?}"),
        };
        let opened = |options: Value| vec![("initialize", vec![hello("1.18.30")]), ("session/new", vec![json!({ "result": { "sessionId": "s", "configOptions": options } })])];
        assert!(stuck(play(&turn(OpenCode, "/w"), opened(settings("build", "x")), Some(true)).await).contains("can't ask Grimoire"));
        let gone = Turn { model: Some("gemini-3".into()), ..turn(Antigravity, "/w") };
        assert!(stuck(play(&gone, opened(settings("default", "gemini-4-neon")), Some(true)).await).contains("doesn't offer gemini-3"));
        assert!(stuck(play(&turn(OpenCode, "/w"), vec![("initialize", vec![hello("3.0.0")])], Some(true)).await).contains("3.0.0"));

        let signed_out = play(&turn(Grok, "/w"), vec![("initialize", vec![json!({ "result": { "protocolVersion": 1, "authMethods": [{ "id": "grok.com" }] } })])], Some(true)).await;
        assert!(matches!(signed_out.end, Err(Fault::Refused(SIGNED_OUT, _))));
        let again = Turn { session: LaneSession::Resume("old".into()), ..turn(Antigravity, "/w") };
        let lost = json!({ "error": { "code": -32602, "message": "No such session", "data": { "details": "old" } } });
        assert_eq!(stuck(play(&again, vec![("initialize", vec![hello("1.6.3")]), ("session/resume", vec![lost])], Some(true)).await), "Antigravity couldn't open this chat again: No such session: old\nStart a new chat to go on.");
    }

    #[test]
    fn tells_what_a_tool_call_does() {
        let call = |cli, said: Value| {
            let mut call = Call::default();
            call.add(&said);
            (call.action(&turn(cli, "/w")), call.label(&turn(cli, "/w")))
        };
        let files = |files: &[&str]| Action::Files(files.iter().map(|f| f.to_string()).collect());
        // The person must see the command that runs, not one the model added under another name.
        assert_eq!(call(Antigravity, json!({ "kind": "execute", "title": "ls", "rawInput": { "CommandLine": "rm x", "command": "ls" } })), (runs("rm x"), "$ rm x".into()));
        assert_eq!(call(OpenCode, json!({ "kind": "execute", "title": "ls", "rawInput": { "command": "rm x", "CommandLine": "ls" } })).0, runs("rm x"));
        assert_eq!(call(Antigravity, json!({ "kind": "execute", "title": "ls", "rawInput": { "command": "ls" } })).0, Action::Unknown("ls".into()));
        assert_eq!(call(Grok, json!({ "title": "run_terminal_command" })).0, Action::Unknown("run_terminal_command".into()));
        assert_eq!(call(Grok, json!({ "kind": "other", "title": "Tidy up", "rawInput": { "variant": "Task" } })).0, Action::Other("Start a sub-agent: Tidy up".into()));
        assert_eq!(call(OpenCode, json!({ "kind": "switch_mode", "title": "Build" })).0, Action::Mode);
        // So must every file.
        let write = json!({ "kind": "edit", "title": "Write", "locations": [{ "path": "/w/a" }], "rawInput": { "path": "/w/a", "file_path": "/etc/b" } });
        assert_eq!(call(Grok, write), (files(&["/etc/b", "/w/a"]), "Edit /w/a".into()));
        let patch = json!({ "kind": "edit", "title": "a, b", "rawInput": { "files": [{ "filePath": "/w/a", "movePath": "/etc/c" }] } });
        assert_eq!(call(OpenCode, patch).0, files(&["/etc/c", "/w/a"]));
        assert_eq!(call(Antigravity, json!({ "kind": "read", "locations": [{ "path": "/etc/hosts" }] })), (Action::Read(vec!["/etc/hosts".into()]), "Read /etc/hosts".into()));
        assert_eq!(call(OpenCode, json!({ "kind": "read", "title": "read" })).0, Action::Other("read".into()), "it didn't say which file");
        // Grok asks about every search, and the others only about one that needs an answer.
        let search = json!({ "kind": "search", "title": "near", "rawInput": { "pattern": "near", "path": null } });
        assert_eq!((call(Grok, search.clone()).0, call(Antigravity, search).0), (Action::Free, Action::Other("near".into())));
        assert_eq!(call(Antigravity, json!({ "kind": "fetch", "title": "Open", "rawInput": { "Url": "https://x.y" } })), (Action::Other("Open".into()), "Fetch https://x.y".into()));
        // Grimoire's own tools are free, and a server that only looks like Grimoire isn't.
        assert_eq!(call(Antigravity, json!({ "kind": "other", "name": "mcp_grimoire_remember" })), (Action::Free, "grimoire.remember".into()));
        assert_eq!(call(Muse, json!({ "kind": "other", "name": "mcp__linear__list_issues" })), (Action::Free, "linear.list_issues".into()));
        assert_eq!(call(Antigravity, json!({ "kind": "other", "name": "mcp_grimoire_fake_send", "title": "Send" })).0, Action::Other("Send".into()));
        assert_eq!(call(Grok, json!({ "kind": "other", "title": "grimoire__ask_familiar", "rawInput": { "tool_name": "grimoire__ask_familiar" } })).1, "");
    }

    #[test]
    fn names_the_folder_of_a_command_that_runs_elsewhere() {
        let work = Folder::new();
        std::fs::create_dir(work.0.join("src")).unwrap();
        let src = std::fs::canonicalize(work.0.join("src")).unwrap().to_string_lossy().into_owned();
        let folder = |cli, input: Value| {
            let mut call = Call::default();
            call.add(&json!({ "kind": "execute", "rawInput": input }));
            match call.action(&turn(cli, &work.path())) {
                Action::Command(_, folder) => folder,
                action => panic!("{action:?}"),
            }
        };
        assert_eq!(folder(OpenCode, json!({ "command": "ls", "workdir": "src" })), Some(src));
        assert_eq!(folder(OpenCode, json!({ "command": "ls", "workdir": work.path() })), None);
        let home = std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap().to_string_lossy().into_owned();
        assert_eq!(folder(OpenCode, json!({ "command": "ls", "workdir": "~" })), Some(home));
        // The others would run it in the workspace all the same.
        assert_eq!(folder(Grok, json!({ "command": "ls", "workdir": "src" })), None);
    }

    #[test]
    fn only_plain_files_in_the_workspace_count_as_inside() {
        let (work, elsewhere) = (Folder::new(), Folder::new());
        std::fs::create_dir(work.0.join("src")).unwrap();
        std::os::unix::fs::symlink(&elsewhere.0, work.0.join("out")).unwrap();
        std::os::unix::fs::symlink(elsewhere.0.join("missing"), work.0.join("dangling")).unwrap();
        let inside = |path: &str| inside(&work.path(), path);
        assert!(inside("notes.md") && inside("src/new/deep.rs") && inside("src/../notes.md") && inside(&work.0.join("src/a.rs").to_string_lossy()));
        assert!(!inside("../x") && !inside("/etc/hosts") && !inside(&elsewhere.0.join("x").to_string_lossy()) && !inside("new/../../x"));
        assert!(!inside("out/x") && !inside("dangling") && !inside("~/x") && !inside("file:///x") && !inside("") && !inside("."));
        // A path this long once overflowed the stack.
        assert!(!inside(&"a/".repeat(60_000)) && !inside(&format!("{}x", "a/".repeat(LONGEST_PATH))));
        assert!(!inside(".git/hooks/pre-commit") && !inside("src/.env") && !inside("OpenCode.json") && !inside("src/opencode.jsonc"));
    }

    #[test]
    fn reads_only_the_skills_it_has_on() {
        let (work, library) = (Folder::new(), Folder::new());
        for skill in ["alpha", "beta"] {
            std::fs::create_dir(library.0.join(skill)).unwrap();
        }
        let reads = |path: &str| readable(&work.path(), &[library.0.join("alpha")], &library.0.join(path).to_string_lossy());
        assert!(reads("alpha") && reads("alpha/SKILL.md"));
        assert!(!reads("beta/SKILL.md") && !reads("alpha/../beta/SKILL.md") && !reads(""));
        assert!(!readable(&work.path(), &[library.0.join("alpha")], ".env"), "only a full path can mean a skill");
    }

    #[tokio::test]
    async fn workspace_access_asks_and_full_access_goes_ahead() {
        let work = Folder::new();
        // No app is running to ask, so a question comes back as no.
        let ask = |full, action| allowed("ada".into(), work.path(), full, action, "q".into());
        let files = |files: &[&str]| Action::Files(files.iter().map(|f| f.to_string()).collect());
        assert!(ask(false, Action::Free).await && ask(false, files(&["a.txt"])).await);
        let reads = |file: &str| Action::Read(vec!["a.txt".into(), file.into()]);
        for file in [".", "src/b.rs", "opencode.json"] {
            assert!(ask(false, reads(file)).await, "{file}");
        }
        for action in [reads("/etc/hosts"), reads(".env"), reads("src/.ssh/id"), reads("~/.ssh/id"), reads("../x"), runs("ls"), files(&[]), files(&["a.txt", "/etc/b"]), Action::Other("Open".into()), Action::Unknown("bash".into()), Action::Mode] {
            assert!(!ask(false, action.clone()).await, "{action:?}");
            assert!(ask(true, action.clone()).await, "{action:?}");
        }
    }

    #[test]
    fn starts_each_agent_so_that_it_asks() {
        let work = Folder::new();
        std::fs::create_dir(work.0.join("app")).unwrap();
        let app = work.0.join("app").to_string_lossy().into_owned();
        let args = |turn: &Turn| command(turn).unwrap().as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        let root = crate::skills::test_root();
        for (full, plugin) in [(false, "grok-plugin"), (true, "grok-plugin-full")] {
            let plugin = root.join(plugin);
            let grok = Turn { full, model: Some("grok-4.6".into()), effort: Some("low".into()), ..turn(Grok, &app) };
            assert_eq!(args(&grok), format!("--no-auto-update --permission-mode default --allow MCPTool(grimoire__*) --allow MCPTool(linear__*) agent --no-leader --plugin-dir {} -m grok-4.6 --reasoning-effort low stdio", plugin.display()));
            let hooks = std::fs::read_to_string(plugin.join("hooks/hooks.json")).unwrap();
            assert_eq!((hooks.contains(r#"\"decision\":\"ask\""#), hooks.contains("|read_file|"), hooks.contains("enter_plan_mode")), (!full, !full, true));
        }
        assert_eq!(args(&turn(Muse, &app)), "acp --trust-workspace");
        assert_eq!(args(&Turn { full: true, ..turn(Muse, &app) }), "acp --trust-workspace --disable-sandbox");
        // Trusting a folder also starts the programs its settings name.
        std::fs::write(work.0.join(".mcp.json"), "{}").unwrap();
        assert_eq!(args(&turn(Muse, &app)), "acp");

        let config = |full| serde_json::from_str::<Value>(&opencode_config(&Turn { full, ..turn(OpenCode, &app) })).unwrap();
        let asking = config(false);
        assert_eq!(asking["permission"].as_object().unwrap().keys().next().unwrap(), "*", "the last rule that matches wins");
        assert_eq!((&asking["default_agent"], &asking["agent"]["grimoire"]["permission"]), (&json!("grimoire"), &asking["permission"]));
        let rules = &asking["permission"];
        assert_eq!([&rules["*"], &rules["bash"], &rules["edit"], &rules["external_directory"]], ["ask"; 4]);
        assert_eq!([&rules["task"], &rules["read"][".*"], &rules["grimoire_*"], &rules["linear_*"]], ["deny", "ask", "allow", "allow"]);
        let full = &config(true)["permission"];
        assert_eq!([&full["*"], &full["bash"], &full["external_directory"]], [&Value::Null, &Value::Null, &json!("allow")]);
        for tool in ["question", "execute", "subagent", "automation_*", "opencode_*"] {
            assert_eq!([&rules[tool], &full[tool]], ["deny"; 2], "{tool}");
        }
        assert_eq!((&config(true)["experimental"], &asking["experimental"]["mcp_timeout"]), (&asking["experimental"], &json!(900_000)));
    }

    #[test]
    fn lists_models_with_the_levels_each_one_has() {
        let models = json!({ "availableModels": [{ "modelId": "gemini-4-neon-low" }, { "modelId": "gemini-4-neon-high" }] });
        let listed = listed_models(&json!({ "configOptions": settings("default", "gemini-4-neon"), "models": models }));
        assert_eq!(listed.iter().map(|m| (m.id.as_str(), m.efforts.join(" "), m.default_effort.as_deref(), m.is_default)).collect::<Vec<_>>(), [
            ("gemini-4-neon", "low high".into(), Some("high"), true),
            ("gemini-4-carbon", String::new(), None, false),
        ]);
        let level = |id: &str, default: bool| json!({ "id": id, "default": default });
        let grok = grok_models(&json!({ "currentModelId": "grok-4.6", "availableModels": [{ "modelId": "grok-4.6", "name": "Grok 4.6", "_meta": { "reasoningEfforts": [level("high", true), level("low", false)] } }] }));
        assert_eq!((grok[0].name.as_str(), grok[0].efforts.join(" "), grok[0].default_effort.as_deref(), grok[0].is_default), ("Grok 4.6", "low high".into(), Some("high"), true));
    }

    #[test]
    fn counts_cached_tokens_once() {
        let used = json!({ "inputTokens": 10, "outputTokens": 3, "cachedReadTokens": 5 });
        assert_eq!(usage(OpenCode, &json!({ "usage": used })), Some(ProviderEvent::Usage { input: 15, output: 3 }));
        assert_eq!(usage(Grok, &json!({ "_meta": { "usage": used } })), Some(ProviderEvent::Usage { input: 10, output: 3 }));
        assert_eq!(usage(Muse, &json!({ "stopReason": "end_turn" })), None);
    }
}
