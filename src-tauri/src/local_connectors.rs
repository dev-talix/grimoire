//! Local connectors: MCP servers the person already installed on this Mac, like Convex's, shadcn/ui's
//! or Mailgun's, or one of their own. A familiar's Claude or Codex starts each one over stdio.
//!
//! The person sets each one up explicitly: an absolute path to an installed executable and its
//! arguments. Grimoire never installs or downloads anything, never runs a server itself, and never
//! goes through a shell, so nothing in a path or an argument gets expanded. A server that needs a
//! credential reads it from the CLI's own sign-in (like `convex login`) or from environment variables
//! the person names here; Grimoire stores and writes only the names, never the values.
//!
//! A server runs only for the familiars the person turned it on for, and only in such a familiar's
//! main chat on this Mac. Side conversations, helpers, check-ins and memory reviews run without them,
//! and so do familiars on another Mac or on a linked Mac.

use crate::db::{now_ms, Agent, Db};
use crate::AppState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, State};

pub const CHANGED: &str = "local_connectors_changed";
/// The settings row that holds every local connector as JSON.
const SETTING: &str = "local_connectors";
const MAX_ARGS: usize = 32;
const MAX_ARG_LEN: usize = 1024;
const MAX_ENV: usize = 16;

/// A local MCP server whose setup Grimoire knows. The person still picks the installed executable.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// The arguments that start the server's stdio MCP mode.
    pub args: &'static [&'static str],
    /// Environment variables the server needs, by name.
    pub env: &'static [&'static str],
    /// The executable's usual file name, to help the person find it.
    pub executable: &'static str,
    pub setup: &'static str,
    pub docs: &'static str,
}

/// Each preset's command was checked against the package's `bin` and its official docs.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "convex",
        name: "Convex",
        description: "Tables, data, functions and logs in your Convex deployments",
        args: &["mcp", "start"],
        env: &[],
        executable: "convex",
        setup: "Pick the convex CLI in your project's node_modules/.bin, or a global install. It uses the CLI's own sign-in from `npx convex login`, \
                which you run yourself in Terminal, and your project's .env.local. Add `--project-dir` and the project's path to keep it to one project. \
                Production deployments stay off.",
        docs: "https://docs.convex.dev/ai/convex-mcp-server",
    },
    Preset {
        id: "shadcn",
        name: "shadcn/ui",
        description: "Browse, search and add components from shadcn/ui and your registries",
        args: &["mcp"],
        env: &[],
        executable: "shadcn",
        setup: "Pick the shadcn CLI in your project's node_modules/.bin, or a global install. Private registries come from the project's \
                components.json, and their tokens from the project's .env.local, which Grimoire never reads.",
        docs: "https://ui.shadcn.com/docs/mcp",
    },
    Preset {
        id: "mailgun",
        name: "Mailgun",
        description: "Send email, and read domains, logs and stats in Mailgun",
        args: &[],
        env: &["MAILGUN_API_KEY"],
        executable: "mailgun-mcp-server",
        setup: "Install it yourself with `npm install -g @mailgun/mcp-server`, then pick the mailgun-mcp-server it adds to your npm bin folder. \
                It reads MAILGUN_API_KEY, and MAILGUN_API_REGION for EU accounts, from Grimoire's environment. Finder won't inherit shell variables. A key with send access lets this familiar email people without another confirmation.",
        docs: "https://documentation.mailgun.com/docs/mailgun/mcp",
    },
];

/// A local connector as Grimoire keeps it. It holds no credentials.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServer {
    pub id: String,
    pub name: String,
    /// The MCP server name familiars see, like `convex` in `mcp__convex__tables`.
    pub key: String,
    pub preset: Option<String>,
    /// An absolute path to the executable.
    pub command: String,
    pub args: Vec<String>,
    /// Names of the environment variables passed on to the server.
    pub env: Vec<String>,
    /// The familiars that have it turned on.
    pub agents: Vec<String>,
    pub created_at: i64,
}

/// A local connector as the settings page shows it, with what would keep it from starting now.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerView {
    #[serde(flatten)]
    pub server: LocalServer,
    /// Why the executable or its arguments won't do, from a file check that runs nothing.
    pub problem: Option<String>,
    /// Named variables Grimoire's environment doesn't have.
    pub missing_env: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NewLocalServer {
    pub preset: Option<String>,
    pub name: Option<String>,
    pub command: String,
    /// The preset's arguments when left out.
    pub args: Option<Vec<String>>,
    /// The preset's variables when left out.
    pub env: Option<Vec<String>>,
}

/// What a familiar's CLI starts for one local connector.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Launch {
    pub key: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<String>,
}

static DB: OnceLock<Arc<Db>> = OnceLock::new();
/// Saves read, change and write the whole list, so they take turns.
static WRITE: Mutex<()> = Mutex::new(());

pub fn install(db: Arc<Db>) {
    let _ = DB.set(db);
}

// ---- Checks ----

/// Shells, and runners that fetch packages or run inline code, which would bring back the
/// interpolation and downloads that an executable path and its arguments avoid.
const BLOCKED: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh", "env", "sudo", "osascript", "npx", "npm", "pnpm", "yarn", "bunx", "bun", "deno", "uvx", "uv",
    "pipx", "corepack",
];
/// Interpreters that are fine with a script path but not with code in an argument.
const INTERPRETERS: &[&str] = &["node", "python", "python3", "ruby", "perl", "php"];
const INLINE_CODE: &[&str] = &["-e", "--eval", "-p", "--print", "-c"];

fn program_name(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    // python3.12 and node22 are still python and node.
    name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.').to_string()
}

fn blocked(name: &str) -> bool {
    BLOCKED.contains(&name) || name.starts_with("npx-") || name.starts_with("npm-")
}

/// Checks the executable without running it: an absolute path to an executable file that isn't a
/// shell or a package runner, by its own name or the name it links to.
pub fn check_command(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw.trim());
    if raw.chars().any(char::is_control) {
        return Err("The executable path has a line break or another control character in it.".into());
    }
    if !path.is_absolute() {
        return Err("Give the full path to the executable, starting with /. Grimoire doesn't search your PATH.".into());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Give the executable's path without `..` in it.".into());
    }
    let meta = std::fs::metadata(&path).map_err(|_| format!("Nothing is installed at {}.", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a file.", path.display()));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(format!("{} isn't executable.", path.display()));
    }
    let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    for name in [program_name(&path), program_name(&target)] {
        if blocked(&name) {
            return Err(format!(
                "Grimoire doesn't start servers through `{name}`, which could run a shell or download a package. Pick the server's own installed executable."
            ));
        }
    }
    Ok(path)
}

const SECRET_WORDS: &[&str] = &["token", "secret", "password", "passwd", "apikey", "api-key", "api_key", "credential", "auth"];
const SECRET_PREFIXES: &[&str] = &["sk-", "sk_live_", "sk_test_", "rk_live_", "ghp_", "gho_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "key-", "akia", "bearer ", "basic "];

/// Whether an argument looks like it carries a credential, which `ps` would show to anyone on the Mac.
fn looks_secret(arg: &str) -> bool {
    let lower = arg.to_lowercase();
    if let Some(flag) = lower.strip_prefix('-') {
        let name = flag.trim_start_matches('-').split('=').next().unwrap_or_default();
        let names_a_place = ["file", "path", "dir", "env", "url"].iter().any(|end| name.ends_with(end));
        if SECRET_WORDS.iter().any(|w| name.contains(w)) && !names_a_place {
            return true;
        }
    }
    if SECRET_PREFIXES.iter().any(|p| lower.starts_with(p)) || (lower.starts_with("eyj") && lower.len() > 30) {
        return true;
    }
    // A login in a URL, like https://user:pass@host.
    lower.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|host| host.contains('@')))
}

pub fn check_args(command: &Path, args: &[String]) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err(format!("Use at most {MAX_ARGS} arguments."));
    }
    let interpreter = INTERPRETERS.contains(&program_name(command).as_str());
    for arg in args {
        if arg.len() > MAX_ARG_LEN || arg.chars().any(char::is_control) {
            return Err("Each argument has to be one line, under 1,024 characters.".into());
        }
        if arg.contains("${") || arg.contains("$(") || arg.contains('`') {
            return Err(format!("`{arg}` looks like shell syntax. Grimoire passes arguments as they are, so give the value itself."));
        }
        if arg.to_lowercase().starts_with("--dangerously") {
            return Err(format!("Grimoire doesn't start servers with `{arg}`. Leave it out, so the server keeps its safer default."));
        }
        if interpreter && (INLINE_CODE.contains(&arg.as_str()) || arg.starts_with("--eval=") || arg.starts_with("--print=")) {
            return Err("Give the interpreter a script file, not code in an argument.".into());
        }
        if looks_secret(arg) {
            return Err(
                "That argument looks like it holds a credential, which any app on this Mac could read from the process list. \
                 Put it in an environment variable and add the variable's name instead."
                    .into(),
            );
        }
    }
    Ok(())
}

/// Variables that change how a program or the familiar's CLI starts, which a server's setup has no business setting.
const RESERVED_ENV: &[&str] = &["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "PWD", "LANG", "TERM", "NODE_OPTIONS", "NODE_PATH", "PYTHONPATH", "PYTHONSTARTUP", "PYTHONHOME", "RUBYOPT", "PERL5OPT", "BASH_ENV", "ENV", "ZDOTDIR"];
const RESERVED_ENV_PREFIXES: &[&str] = &["DYLD_", "LD_", "LC_", "ANTHROPIC_", "CLAUDE", "OPENAI_", "CODEX_", "GRIMOIRE_"];

/// Checks the variable names, and returns them trimmed and without repeats.
pub fn check_env(names: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        if name.contains('=') {
            return Err("Give only the variable's name, like MAILGUN_API_KEY. Grimoire never stores its value.".into());
        }
        let valid = name.len() <= 64
            && name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !valid {
            return Err(format!("`{name}` isn't a variable name. Use capital letters, digits and _, like MAILGUN_API_KEY."));
        }
        if RESERVED_ENV.contains(&name) || RESERVED_ENV_PREFIXES.iter().any(|p| name.starts_with(p)) {
            return Err(format!("{name} changes how programs start, so a local connector can't take it."));
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    if out.len() > MAX_ENV {
        return Err(format!("Use at most {MAX_ENV} variables."));
    }
    Ok(out)
}

/// A server name for the CLIs: lowercase letters, digits, `-` and `_`, not one in `taken`.
fn server_key(wanted: &str, taken: &[String]) -> String {
    let base: String = wanted.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let base = match base.trim_matches('_') {
        "" | crate::tools::SERVER_NAME => "local".to_string(),
        b => b.chars().take(32).collect(),
    };
    (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}_{n}") }).find(|k| !taken.contains(k)).unwrap_or(base)
}

fn missing_env(names: &[String], has: &impl Fn(&str) -> bool) -> Vec<String> {
    names.iter().filter(|n| !has(n)).cloned().collect()
}

fn present(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

// ---- Storage ----

pub fn list(db: &Db) -> Result<Vec<LocalServer>, String> {
    let Some(raw) = db.setting(SETTING)? else { return Ok(vec![]) };
    let mut servers: Vec<LocalServer> = serde_json::from_str(&raw).map_err(|e| format!("Grimoire couldn't read its local connectors: {e}"))?;
    // A deleted familiar drops off.
    let agents: Vec<String> = db.list_agents()?.into_iter().map(|a| a.id).collect();
    for server in &mut servers {
        server.agents.retain(|id| agents.contains(id));
    }
    Ok(servers)
}

fn save(db: &Db, servers: &[LocalServer]) -> Result<(), String> {
    db.set_setting(SETTING, &serde_json::to_string(servers).map_err(|e| e.to_string())?)
}

fn view(server: LocalServer, has: &impl Fn(&str) -> bool) -> LocalServerView {
    let problem = check_command(&server.command).and_then(|path| check_args(&path, &server.args)).err();
    let missing_env = missing_env(&server.env, has);
    LocalServerView { server, problem, missing_env }
}

pub fn add(db: &Db, input: NewLocalServer) -> Result<LocalServer, String> {
    let preset = input.preset.as_deref().map(|id| PRESETS.iter().find(|p| p.id == id).ok_or("Grimoire doesn't know that local connector.")).transpose()?;
    let command = check_command(&input.command)?;
    let args = input.args.unwrap_or_else(|| preset.map_or(vec![], |p| p.args.iter().map(|a| a.to_string()).collect()));
    check_args(&command, &args)?;
    let env = check_env(&input.env.unwrap_or_else(|| preset.map_or(vec![], |p| p.env.iter().map(|e| e.to_string()).collect())))?;
    let name = match (input.name.as_deref().map(str::trim).filter(|n| !n.is_empty()), preset) {
        (Some(name), _) => name.chars().filter(|c| !c.is_control()).take(40).collect(),
        (None, Some(p)) => p.name.to_string(),
        (None, None) => command.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Local server".into()),
    };
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut servers = list(db)?;
    let mut taken: Vec<String> = servers.iter().map(|s| s.key.clone()).collect();
    taken.extend(crate::connectors::list(db)?.into_iter().map(|c| c.key));
    let server = LocalServer {
        id: uuid::Uuid::new_v4().to_string(),
        key: server_key(preset.map_or(name.as_str(), |p| p.id), &taken),
        name,
        preset: preset.map(|p| p.id.to_string()),
        command: command.to_string_lossy().into_owned(),
        args,
        env,
        agents: vec![],
        created_at: now_ms(),
    };
    servers.push(server.clone());
    save(db, &servers)?;
    Ok(server)
}

pub fn remove(db: &Db, id: &str) -> Result<(), String> {
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut servers = list(db)?;
    servers.retain(|s| s.id != id);
    save(db, &servers)
}

/// Why `agent` can't have local connectors, if it can't.
fn ineligible(agent: &Agent) -> Option<String> {
    if crate::link::is_remote(&agent.id) {
        Some("A familiar on a linked Mac uses that Mac's own connectors.".into())
    } else if agent.host.is_some() {
        Some(format!("{} runs on another Mac, and local connectors run only on this one.", agent.name))
    } else if !agent.provider.codex_or_claude() {
        Some(format!("{} can't use local connectors. They work with Claude and Codex familiars.", agent.name))
    } else {
        None
    }
}

/// Turns the connector `id` on for exactly `agent_ids`.
pub fn set_access(db: &Db, id: &str, agent_ids: &[String]) -> Result<LocalServer, String> {
    let mut agents: Vec<String> = Vec::new();
    for agent_id in agent_ids {
        if crate::link::is_remote(agent_id) {
            return Err("A familiar on a linked Mac uses that Mac's own connectors.".into());
        }
        let agent = db.get_agent(agent_id)?.ok_or("That familiar no longer exists.")?;
        if let Some(reason) = ineligible(&agent) {
            return Err(reason);
        }
        if !agents.contains(agent_id) {
            agents.push(agent_id.clone());
        }
    }
    let _write = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut servers = list(db)?;
    let server = servers.iter_mut().find(|s| s.id == id).ok_or("That local connector was removed.")?;
    server.agents = agents;
    let changed = server.clone();
    save(db, &servers)?;
    Ok(changed)
}

// ---- Launching ----

/// The local connectors `agent` gets in this turn. Empty unless it's the familiar's main chat
/// (`main_chat`), on this Mac, in Claude or Codex. A server whose executable, arguments or named
/// variables don't check out is left out, and only its name and the reason are logged.
pub fn for_turn(agent: &Agent, main_chat: bool) -> Vec<Launch> {
    match DB.get() {
        Some(db) if main_chat => launches(db, agent, &present),
        _ => vec![],
    }
}

fn launches(db: &Db, agent: &Agent, has: &impl Fn(&str) -> bool) -> Vec<Launch> {
    if ineligible(agent).is_some() {
        return vec![];
    }
    let servers = list(db).unwrap_or_else(|e| {
        eprintln!("Local connectors are off for this turn: {e}");
        vec![]
    });
    servers
        .into_iter()
        .filter(|s| s.agents.contains(&agent.id))
        .filter_map(|s| {
            let ready = check_command(&s.command).and_then(|path| check_args(&path, &s.args)).and_then(|_| {
                let missing = missing_env(&s.env, has);
                if missing.is_empty() { Ok(()) } else { Err(format!("Grimoire's environment has no {}.", missing.join(", "))) }
            });
            match ready {
                Ok(()) => Some(Launch { key: s.key, command: s.command, args: s.args, env: s.env }),
                Err(reason) => {
                    eprintln!("Local connector {} is off for this turn: {reason}", s.name);
                    None
                }
            }
        })
        .collect()
}

/// Changes whenever what `agent`'s main chat would start changes, so its CLI picks it up.
pub fn signature(agent: &Agent) -> String {
    serde_json::to_string(&for_turn(agent, true)).unwrap_or_default()
}

/// A server entry for Claude's `--mcp-config`. Each variable is a `${NAME}` reference Claude fills in
/// from its own environment when it starts the server, so no value is written down.
pub fn claude_server(launch: &Launch) -> Value {
    let mut server = json!({ "command": launch.command, "args": launch.args });
    if !launch.env.is_empty() {
        server["env"] = Value::Object(launch.env.iter().map(|n| (n.clone(), json!(format!("${{{n}}}")))).collect());
    }
    server
}

/// A server entry for Codex's `mcp_servers`. `env_vars` passes the named variables on from Codex's
/// environment, so no value is written down. It starts in the familiar's workspace, because one app
/// server serves every familiar. The person turned it on for this familiar, so like a connector its
/// tools are pre-approved; shell commands still go through Grimoire's rules.
pub fn codex_server(launch: &Launch, workspace: &str) -> Value {
    json!({
        "command": launch.command,
        "args": launch.args,
        "env_vars": launch.env,
        "cwd": workspace,
        "default_tools_approval_mode": "approve",
    })
}

// ---- Commands ----

#[tauri::command]
pub fn local_connector_presets() -> Vec<Preset> {
    PRESETS.to_vec()
}

#[tauri::command]
pub fn list_local_connectors(state: State<AppState>) -> Result<Vec<LocalServerView>, String> {
    Ok(list(&state.db)?.into_iter().map(|s| view(s, &present)).collect())
}

#[tauri::command]
pub fn add_local_connector(app: AppHandle, state: State<AppState>, input: NewLocalServer) -> Result<LocalServerView, String> {
    let server = add(&state.db, input)?;
    let _ = app.emit(CHANGED, ());
    Ok(view(server, &present))
}

#[tauri::command]
pub fn remove_local_connector(app: AppHandle, state: State<AppState>, id: String) -> Result<(), String> {
    remove(&state.db, &id)?;
    let _ = app.emit(CHANGED, ());
    Ok(())
}

#[tauri::command]
pub fn set_local_connector_access(app: AppHandle, state: State<AppState>, id: String, agent_ids: Vec<String>) -> Result<LocalServerView, String> {
    let server = set_access(&state.db, &id, &agent_ids)?;
    let _ = app.emit(CHANGED, ());
    Ok(view(server, &present))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Avatar, Provider};
    use std::os::unix::fs::symlink;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("grimoire-local-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn file(&self, name: &str, mode: u32) -> String {
            let path = self.0.join(name);
            std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path.to_string_lossy().into_owned()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn agent(id: &str, provider: Provider, host: Option<&str>) -> Agent {
        Agent {
            id: id.into(),
            name: id.into(),
            provider,
            model: None,
            workspace: format!("/tmp/{id}"),
            access: Access::Workspace,
            session_id: None,
            avatar: Avatar::for_seed(id),
            effort: None,
            active_model: None,
            coven_id: None,
            host: host.map(String::from),
            created_at: now_ms(),
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn takes_only_an_installed_absolute_executable() {
        let dir = Dir::new();
        let ok = dir.file("convex", 0o755);
        assert_eq!(check_command(&ok).unwrap(), PathBuf::from(&ok));
        assert!(check_command("convex").unwrap_err().contains("full path"));
        assert!(check_command(&format!("{}/../x/convex", dir.0.display())).unwrap_err().contains(".."));
        assert!(check_command(&dir.0.join("missing").to_string_lossy()).unwrap_err().contains("Nothing is installed"));
        assert!(check_command(&dir.0.to_string_lossy()).unwrap_err().contains("isn't a file"));
        assert!(check_command(&dir.file("plain", 0o644)).unwrap_err().contains("isn't executable"));
        assert!(check_command(&format!("{ok}\n")).unwrap_err().contains("control"));
    }

    #[test]
    fn refuses_shells_and_package_runners_even_behind_a_link() {
        let dir = Dir::new();
        for name in ["npx", "bash", "zsh", "env", "uvx", "pnpm", "bunx", "npx-cli.js"] {
            assert!(check_command(&dir.file(name, 0o755)).unwrap_err().contains("doesn't start servers through"), "{name}");
        }
        let link = dir.0.join("mailgun-mcp-server");
        symlink(dir.0.join("npx"), &link).unwrap();
        assert!(check_command(&link.to_string_lossy()).is_err());
        assert!(check_command(&dir.file("node22", 0o755)).is_ok(), "an interpreter with a script is fine");
    }

    #[test]
    fn refuses_shell_syntax_inline_code_and_secrets_in_arguments() {
        let server = Path::new("/opt/homebrew/bin/convex");
        assert!(check_args(server, &strings(&["mcp", "start", "--project-dir", "/Users/me/app"])).is_ok());
        for bad in ["${HOME}", "$(whoami)", "`id`", "--dangerously-enable-production-deployments", "two\nlines"] {
            assert!(check_args(server, &strings(&[bad])).is_err(), "{bad}");
        }
        for secret in ["--api-key=abc", "--token", "--auth-token=x", "sk-live-123", "key-3ax6xnjp29jd6fds4gc373sgvjxteol0", "https://me:pw@registry.example.com", "Bearer abc"] {
            assert!(check_args(server, &strings(&[secret])).unwrap_err().contains("credential"), "{secret}");
        }
        assert!(check_args(server, &strings(&["--token-file", "/Users/me/.token", "--env-file", ".env.local"])).is_ok());
        let node = Path::new("/usr/local/bin/node");
        assert!(check_args(node, &strings(&["/Users/me/server.js"])).is_ok());
        assert!(check_args(node, &strings(&["-e", "require('x')"])).is_err());
        assert!(check_args(Path::new("/usr/bin/python3.12"), &strings(&["-c", "print(1)"])).is_err());
        assert!(check_args(server, &vec!["a".to_string(); MAX_ARGS + 1]).is_err());
    }

    #[test]
    fn keeps_variable_names_only() {
        assert_eq!(check_env(&strings(&[" MAILGUN_API_KEY ", "", "MAILGUN_API_REGION", "MAILGUN_API_KEY"])).unwrap(), strings(&["MAILGUN_API_KEY", "MAILGUN_API_REGION"]));
        assert!(check_env(&strings(&["MAILGUN_API_KEY=key-123"])).unwrap_err().contains("only the variable's name"));
        assert!(check_env(&strings(&["mailgun_key"])).is_err());
        for reserved in ["PATH", "NODE_OPTIONS", "DYLD_INSERT_LIBRARIES", "ANTHROPIC_API_KEY", "GRIMOIRE_TOOLS_TOKEN", "OPENAI_API_KEY"] {
            assert!(check_env(&strings(&[reserved])).is_err(), "{reserved}");
        }
    }

    #[test]
    fn names_servers_uniquely_and_never_grimoire() {
        let taken = strings(&["convex", "linear"]);
        assert_eq!(server_key("convex", &taken), "convex_2");
        assert_eq!(server_key("shadcn/ui", &taken), "shadcn_ui");
        assert_eq!(server_key("Grimoire", &taken), "local");
        assert_eq!(server_key("!!!", &taken), "local");
    }

    fn setup() -> (Db, Dir) {
        let db = Db::open_in_memory().unwrap();
        for a in [
            agent("claude", Provider::Claude, None),
            agent("codex", Provider::Codex, None),
            agent("ssh", Provider::Claude, Some("me@studio")),
            agent("ollama", Provider::Ollama, None),
            agent("grok", Provider::Agent(crate::db::AgentCli::Grok), None),
        ] {
            db.insert_agent(&a).unwrap();
        }
        (db, Dir::new())
    }

    #[test]
    fn adds_presets_with_their_arguments_and_variables() {
        let (db, dir) = setup();
        let convex = add(&db, NewLocalServer { preset: Some("convex".into()), command: dir.file("convex", 0o755), ..Default::default() }).unwrap();
        assert_eq!((convex.name.as_str(), convex.key.as_str(), convex.args.clone()), ("Convex", "convex", strings(&["mcp", "start"])));
        let mailgun = add(&db, NewLocalServer { preset: Some("mailgun".into()), command: dir.file("mailgun-mcp-server", 0o755), ..Default::default() }).unwrap();
        assert_eq!((mailgun.args.clone(), mailgun.env.clone()), (vec![], strings(&["MAILGUN_API_KEY"])));
        let second = add(&db, NewLocalServer { preset: Some("convex".into()), name: Some("Convex staging".into()), command: dir.file("convex", 0o755), args: Some(strings(&["mcp", "start", "--project-dir", "/Users/me/staging"])), ..Default::default() }).unwrap();
        assert_eq!((second.name.as_str(), second.key.as_str()), ("Convex staging", "convex_2"));
        let own = add(&db, NewLocalServer { command: dir.file("billing-mcp", 0o755), ..Default::default() }).unwrap();
        assert_eq!((own.name.as_str(), own.key.as_str(), own.preset.clone()), ("billing-mcp", "billing-mcp", None));
        assert!(add(&db, NewLocalServer { preset: Some("nope".into()), command: dir.file("x", 0o755), ..Default::default() }).is_err());
        assert!(add(&db, NewLocalServer { command: dir.file("y", 0o755), args: Some(strings(&["--api-key=abc"])), ..Default::default() }).is_err());
        assert_eq!(list(&db).unwrap().len(), 4);
        remove(&db, &convex.id).unwrap();
        assert_eq!(list(&db).unwrap().iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["mailgun", "convex_2", "billing-mcp"]);
        let saved = db.setting(SETTING).unwrap().unwrap();
        assert!(!saved.contains("key-") && saved.contains("MAILGUN_API_KEY"), "only names are saved: {saved}");
    }

    #[test]
    fn turns_on_only_for_local_tool_familiars() {
        let (db, dir) = setup();
        let server = add(&db, NewLocalServer { preset: Some("shadcn".into()), command: dir.file("shadcn", 0o755), ..Default::default() }).unwrap();
        assert!(set_access(&db, &server.id, &strings(&["ssh"])).unwrap_err().contains("another Mac"));
        for other in ["ollama", "grok"] {
            assert!(set_access(&db, &server.id, &strings(&[other])).unwrap_err().contains("work with Claude and Codex"));
        }
        assert!(set_access(&db, &server.id, &strings(&["peer:mac:abc"])).unwrap_err().contains("linked Mac"));
        assert!(set_access(&db, &server.id, &strings(&["gone"])).is_err());
        assert!(set_access(&db, "missing", &strings(&["claude"])).is_err());
        let on = set_access(&db, &server.id, &strings(&["claude", "codex", "claude"])).unwrap();
        assert_eq!(on.agents, strings(&["claude", "codex"]));
        db.delete_agent("codex").unwrap();
        assert_eq!(list(&db).unwrap()[0].agents, strings(&["claude"]), "a deleted familiar drops off");
    }

    #[test]
    fn launches_only_ready_servers_the_familiar_has_on() {
        let (db, dir) = setup();
        let shadcn = add(&db, NewLocalServer { preset: Some("shadcn".into()), command: dir.file("shadcn", 0o755), ..Default::default() }).unwrap();
        let mailgun = add(&db, NewLocalServer { preset: Some("mailgun".into()), command: dir.file("mailgun-mcp-server", 0o755), ..Default::default() }).unwrap();
        let broken = add(&db, NewLocalServer { name: Some("Gone".into()), command: dir.file("gone-mcp", 0o755), ..Default::default() }).unwrap();
        for s in [&shadcn, &mailgun, &broken] {
            set_access(&db, &s.id, &strings(&["claude"])).unwrap();
        }
        std::fs::remove_file(&broken.command).unwrap();
        let claude = agent("claude", Provider::Claude, None);
        let none = |_: &str| false;
        let keys = |l: Vec<Launch>| l.into_iter().map(|l| l.key).collect::<Vec<_>>();
        assert_eq!(keys(launches(&db, &claude, &none)), ["shadcn"], "Mailgun waits for its key, and a removed executable is left out");
        let has_key = |n: &str| n == "MAILGUN_API_KEY";
        assert_eq!(keys(launches(&db, &claude, &has_key)), ["shadcn", "mailgun"]);
        assert!(launches(&db, &agent("codex", Provider::Codex, None), &has_key).is_empty(), "not turned on for it");
        assert!(launches(&db, &agent("claude", Provider::Claude, Some("me@studio")), &has_key).is_empty());

        let view = view(list(&db).unwrap().remove(1), &none);
        assert_eq!((view.problem.clone(), view.missing_env.clone()), (None, strings(&["MAILGUN_API_KEY"])));
        let gone = super::view(list(&db).unwrap().remove(2), &none);
        assert!(gone.problem.unwrap().contains("Nothing is installed"));
    }

    #[test]
    fn hidden_turns_get_nothing() {
        assert!(for_turn(&agent("claude", Provider::Claude, None), false).is_empty());
    }

    #[test]
    fn writes_variable_names_never_values() {
        let launch = Launch { key: "mailgun".into(), command: "/opt/homebrew/bin/mailgun-mcp-server".into(), args: vec![], env: strings(&["MAILGUN_API_KEY"]) };
        assert_eq!(claude_server(&launch), json!({ "command": "/opt/homebrew/bin/mailgun-mcp-server", "args": [], "env": { "MAILGUN_API_KEY": "${MAILGUN_API_KEY}" } }));
        let codex = codex_server(&launch, "/Users/me/app");
        assert_eq!(codex["env_vars"], json!(["MAILGUN_API_KEY"]));
        assert_eq!(codex["cwd"], "/Users/me/app");
        assert!(codex.get("env").is_none());
        let plain = Launch { env: vec![], ..launch };
        assert!(claude_server(&plain).get("env").is_none());
    }
}
