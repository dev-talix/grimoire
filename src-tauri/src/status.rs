use crate::db::AgentCli;
use crate::providers::command;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider: &'static str,
    pub installed: bool,
    pub version: Option<String>,
    pub signed_in: Option<bool>,
    pub method: Option<String>,
    pub plan: Option<String>,
    pub detail: Option<String>,
}

async fn run(program: &str, args: &[&str]) -> Option<(bool, String)> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let mut cmd = command(program, &home);
    cmd.args(args).stdin(std::process::Stdio::null());
    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await.ok()?.ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Some((output.status.success(), text.trim().to_string()))
}

fn first_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| w.strip_prefix('v').unwrap_or(w))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'))
        .map(str::to_string)
}

pub fn parse_claude_auth(text: &str) -> (Option<bool>, Option<String>, Option<String>) {
    let start = text.find('{');
    let parsed = start.and_then(|s| serde_json::from_str::<Value>(&text[s..]).ok());
    match parsed {
        Some(json) => {
            let signed_in = json["loggedIn"].as_bool();
            let method = match json["authMethod"].as_str() {
                Some("oauth_token") | Some("claude.ai") => Some("Claude subscription".to_string()),
                Some("api_key") | Some("apiKey") => Some("API key".to_string()),
                Some(other) => Some(other.replace('_', " ")),
                None => None,
            };
            let plan = json["subscriptionType"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
            (signed_in, method, plan)
        }
        None => (None, None, None),
    }
}

pub fn parse_codex_login(text: &str) -> (Option<bool>, Option<String>) {
    let lower = text.to_lowercase();
    if lower.contains("not logged in") {
        (Some(false), None)
    } else if lower.contains("chatgpt") {
        (Some(true), Some("ChatGPT plan".into()))
    } else if lower.contains("api key") {
        (Some(true), Some("API key".into()))
    } else if lower.contains("logged in") {
        (Some(true), None)
    } else {
        (None, None)
    }
}

pub async fn check(provider: &'static str) -> ProviderStatus {
    let version = run(provider, &["--version"]).await;
    let Some((true, version_text)) = version else {
        return ProviderStatus {
            provider,
            installed: false,
            version: None,
            signed_in: None,
            method: None,
            plan: None,
            detail: Some(format!("Install the `{provider}` command-line tool, then check again.")),
        };
    };
    let (signed_in, method, plan) = if provider == "claude" {
        let output = run("claude", &["auth", "status"]).await.map(|(_, t)| t).unwrap_or_default();
        parse_claude_auth(&output)
    } else {
        let output = run("codex", &["login", "status"]).await.map(|(_, t)| t).unwrap_or_default();
        let (signed_in, method) = parse_codex_login(&output);
        (signed_in, method, None)
    };
    let detail = match signed_in {
        Some(false) => Some(format!("Run `{provider} {}` in a terminal to sign in.", if provider == "claude" { "auth login" } else { "login" })),
        None => Some("Could not read the sign-in state. Refresh to try again.".into()),
        Some(true) => None,
    };
    ProviderStatus { provider, installed: true, version: first_version(&version_text), signed_in, method, plan, detail }
}

/// Whether OpenCode holds a GitHub Copilot sign-in. Only a GitHub sign-in counts, never a token or key.
pub fn parse_opencode_auth(text: &str) -> Option<bool> {
    let (_, credentials) = text.split_once("Credentials")?;
    let mut rows = credentials.lines().filter_map(|line| {
        line.trim_start_matches(|c: char| c.is_whitespace() || "│●".contains(c)).strip_prefix("GitHub Copilot ")
    });
    // OpenCode 1.18 still colors the credential type with NO_COLOR set.
    let oauth = rows.next().is_some_and(|kind| kind.trim().trim_start_matches("\x1b[90m").trim_end_matches("\x1b[0m") == "oauth");
    Some(oauth && rows.next().is_none())
}

/// GitHub Copilot through OpenCode. OpenCode runs without Grimoire's environment, as it does for a turn,
/// so a token in the environment doesn't count as signed in.
pub async fn check_copilot() -> ProviderStatus {
    use crate::providers::opencode;
    let status = |installed, version, signed_in, detail: &str| ProviderStatus {
        provider: "copilot",
        installed,
        version,
        signed_in,
        method: (signed_in == Some(true)).then(|| "GitHub account".to_string()),
        plan: None,
        detail: (!detail.is_empty()).then(|| detail.to_string()),
    };
    let version = match opencode::output(&[opencode::COPILOT], &["--version"]).await {
        Ok(out) if out.ok => first_version(&out.text),
        _ => return status(false, None, None, "Install OpenCode from opencode.ai, then check again."),
    };
    if version.as_ref().is_some_and(|v| !v.starts_with("1.")) {
        return status(true, version, None, "GitHub Copilot in Grimoire needs OpenCode 1.");
    }
    match opencode::signed_in().await.ok().flatten() {
        Some(true) => status(true, version, Some(true), ""),
        Some(false) => status(true, version, Some(false), "Click Sign in and choose GitHub Copilot, or run `opencode auth login` in a terminal."),
        None => status(true, version, None, "Could not read the sign-in state. Refresh to try again."),
    }
}

/// The version of an installed CLI, when it gives one.
pub async fn version(program: &str) -> Option<Option<String>> {
    run(program, &["--version"]).await.filter(|(ok, _)| *ok).map(|(_, text)| first_version(&text))
}

/// How many providers OpenCode 1 has a sign-in for, from the last line of `opencode auth list`.
fn opencode_credentials(text: &str) -> Option<u32> {
    text.lines().find_map(|line| line.trim_end().strip_suffix(" credentials")?.rsplit(' ').next()?.parse().ok())
}

/// A coding agent Grimoire runs with its tools on.
pub async fn check_agent(cli: AgentCli) -> ProviderStatus {
    let (name, program) = (cli.name(), cli.program());
    let version = version(program).await;
    let signed_in = match (&version, cli) {
        (None, _) | (_, AgentCli::Muse) => None,
        (_, AgentCli::Antigravity) => run(program, &["login", "--status"]).await.map(|(ok, _)| ok),
        (_, AgentCli::Grok) => crate::providers::agent::grok_signed_in().await,
        (Some(Some(version)), AgentCli::OpenCode) if version.starts_with("1.") => run(program, &["auth", "list"]).await.and_then(|(_, text)| opencode_credentials(&text)).map(|count| count > 0),
        // Otherwise it starts a server that stays on.
        (_, AgentCli::OpenCode) => run(program, &["--standalone", "auth", "list"]).await.filter(|(ok, _)| *ok).map(|(_, text)| !text.contains("No authenticated integrations")),
    };
    let detail = match (&version, signed_in, cli) {
        (None, ..) => Some(format!("Install {name} from {}, then check again.", cli.site())),
        (_, Some(true), _) => None,
        (_, Some(false), _) => Some(format!("Click Sign in, or run `{}` in a terminal.", cli.sign_in())),
        (_, None, AgentCli::Muse) => Some("Muse Code doesn't say whether you're signed in. If a reply says you aren't, click Sign in.".into()),
        (_, None, _) => Some("Could not read the sign-in state. Refresh to try again.".into()),
    };
    ProviderStatus { provider: cli.id(), installed: version.is_some(), version: version.flatten(), signed_in, method: None, plan: None, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_opencode_sign_ins() {
        let list = |count: u32| format!("\x1b[0m\n┌  Credentials \x1b[90m~/.local/share/opencode/auth.json\n│\n●  OpenCode \x1b[90mapi\n│\n└  {count} credentials\n");
        assert_eq!(opencode_credentials(&list(1)), Some(1));
        assert_eq!(opencode_credentials(&list(0)), Some(0));
        assert_eq!(opencode_credentials("Error: no such command"), None);
    }

    #[test]
    fn counts_only_a_github_copilot_sign_in() {
        let list = |rows: &str| format!("┌  Credentials ~/.local/share/opencode/auth.json\n│\n{rows}│\n└  1 credentials");
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot oauth\n")), Some(true));
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot \x1b[90moauth\n")), Some(true));
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot \x1b[90mapi\n")), Some(false));
        assert_eq!(parse_opencode_auth(&list("●  OpenCode api\n")), Some(false));
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot api\n")), Some(false));
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot Enterprise oauth\n")), Some(false));
        assert_eq!(parse_opencode_auth(&list("●  GitHub Copilot api\n●  GitHub Copilot oauth\n")), Some(false));
        assert_eq!(parse_opencode_auth("Error: GitHub Copilot oauth is missing"), None);
    }

    #[test]
    fn reads_claude_auth_json() {
        let text = r#"{"loggedIn": true, "authMethod": "oauth_token", "apiProvider": "firstParty", "subscriptionType": "max"}"#;
        assert_eq!(parse_claude_auth(text), (Some(true), Some("Claude subscription".into()), Some("max".into())));
        assert_eq!(parse_claude_auth(r#"{"loggedIn": false}"#), (Some(false), None, None));
        assert_eq!(parse_claude_auth(r#"{"loggedIn":true,"authMethod":"api_key"}"#), (Some(true), Some("API key".into()), None));
        assert_eq!(parse_claude_auth("command not found"), (None, None, None));
    }

    #[test]
    fn reads_codex_login_text() {
        assert_eq!(parse_codex_login("Logged in using ChatGPT"), (Some(true), Some("ChatGPT plan".into())));
        assert_eq!(parse_codex_login("Logged in using an API key - sk-***"), (Some(true), Some("API key".into())));
        assert_eq!(parse_codex_login("Not logged in"), (Some(false), None));
    }

    #[test]
    fn finds_the_version_number() {
        assert_eq!(first_version("2.1.330 (Claude Code)").as_deref(), Some("2.1.330"));
        assert_eq!(first_version("codex-cli 0.171.0").as_deref(), Some("0.171.0"));
        assert_eq!(first_version("opencode v2.6.7").as_deref(), Some("2.6.7"));
    }
}
