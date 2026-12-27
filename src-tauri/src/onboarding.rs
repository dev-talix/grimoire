//! First-run setup and provider sign-in. The window can only choose a provider in the compiled catalog.

use crate::db::{AgentCli, Cloud};
use crate::providers::command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, State};

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Cli {
    Codex,
    Claude,
    Copilot,
    #[serde(untagged)]
    Cloud(Cloud),
    #[serde(untagged)]
    Agent(AgentCli),
}

const DONE: &str = "onboarding_done";
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

/// One install at a time: two package managers writing the same prefix can break both installs.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// The official installer for each CLI, run by /bin/bash with the PATH Grimoire uses for the CLIs.
/// Claude ships a native installer that needs nothing else. Codex comes from Homebrew, or npm when
/// Homebrew is missing. `pipefail` makes a failed download fail the install.
pub fn install_script(provider: &Cli) -> &'static str {
    match provider {
        Cli::Claude => "set -o pipefail; curl -fsSL https://claude.ai/install.sh | bash",
        Cli::Codex => {
            "if command -v brew >/dev/null 2>&1; then brew install --cask codex; \
             elif command -v npm >/dev/null 2>&1; then npm install -g @openai/codex; \
             else echo 'Install Homebrew from https://brew.sh or Node.js from https://nodejs.org, then try again.' >&2; exit 127; fi"
        }
        // Grimoire doesn't install OpenCode. It only signs in to it.
        Cli::Copilot | Cli::Cloud(_) => "echo 'Install OpenCode from https://opencode.ai, then try again.' >&2; exit 127",
        Cli::Agent(_) => "echo 'Install it from its maker, then try again.' >&2; exit 127",
    }
}

/// The last few lines of an installer's output, for the error message.
pub fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[tauri::command]
pub(crate) fn onboarding_needed(state: State<'_, crate::AppState>) -> Result<bool, String> {
    if state.db.setting(DONE)?.is_some() {
        return Ok(false);
    }
    // Someone with familiars is past setup, even if saving that failed when the first was made.
    if !state.db.list_agents()?.is_empty() {
        state.db.set_setting(DONE, "1")?;
        return Ok(false);
    }
    Ok(true)
}

#[tauri::command]
pub(crate) fn finish_onboarding(state: State<'_, crate::AppState>) -> Result<(), String> {
    state.db.set_setting(DONE, "1")
}

#[tauri::command]
pub(crate) async fn install_provider(provider: Cli) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("Another install is still running. Wait for it to finish.".into());
    }
    let result = install(&provider).await;
    INSTALLING.store(false, Ordering::SeqCst);
    result
}

async fn install(provider: &Cli) -> Result<(), String> {
    let home = crate::home()?;
    let mut cmd = command("/bin/bash", &home.to_string_lossy());
    // Its own process group, so a timeout stops the package manager's children too.
    cmd.args(["-c", install_script(provider)]).stdin(std::process::Stdio::null()).process_group(0);
    let child = cmd.spawn().map_err(|e| format!("Could not start the installer: {e}"))?;
    let group = child.id();
    let output = match tokio::time::timeout(INSTALL_TIMEOUT, child.wait_with_output()).await {
        Ok(output) => output.map_err(|e| format!("The installer stopped unexpectedly: {e}"))?,
        Err(_) => {
            if let Some(pid) = group {
                // SAFETY: killpg only sends a signal to the group this install started.
                unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
            }
            return Err("The install took more than 10 minutes, so Grimoire stopped it.".into());
        }
    };
    if output.status.success() {
        return Ok(());
    }
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Err(format!("The install failed:\n{}", tail(&text, 6)))
}

#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SignInStep {
    Ready,
    Link(String),
    Code(String),
}

fn login(provider: &Cli, key: Option<&str>) -> Result<(&'static str, Vec<&'static str>), String> {
    if let Some(key) = key {
        if !matches!(provider, Cli::Cloud(_)) || key.trim().is_empty() || key.len() > 4096 || key.chars().any(char::is_control) {
            return Err("Enter a valid API key.".into());
        }
    }
    Ok(match provider {
        Cli::Claude => ("claude", vec!["auth", "login"]),
        Cli::Codex => ("codex", vec!["login"]),
        Cli::Copilot => ("opencode", vec!["auth", "login", "--pure", "--provider", "github-copilot"]),
        Cli::Cloud(service) => {
            let mut args = vec!["auth", "login", "--pure", "--provider", service.id()];
            if *service == Cloud::Xai {
                args.extend(["--method", if key.is_some() { "Manually enter API Key" } else { "SuperGrok Subscription" }]);
            } else if key.is_none() {
                return Err("Enter an API key.".into());
            }
            ("opencode", args)
        }
        Cli::Agent(AgentCli::OpenCode) => return Err("Choose a provider for OpenCode.".into()),
        Cli::Agent(cli) => (cli.program(), vec!["login"]),
    })
}

fn device_code(text: &str) -> Option<SignInStep> {
    let code = text.trim().split(|c: char| c.is_control() || c.is_whitespace()).next()?;
    ((6..=16).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .then(|| SignInStep::Code(code.into()))
}

// Never forward raw CLI output. Only the requesting window gets the browser link or device code.
fn sign_in_step(provider: &Cli, line: &str) -> Option<SignInStep> {
    if let Some((_, text)) = line.split_once("Enter code: ").or_else(|| line.split_once("enter code: ")) {
        return device_code(text);
    }
    let start = line.find("https://")?;
    let link = line[start..].split(|c: char| c.is_whitespace() || c.is_control()).next()?;
    let url = tauri::Url::parse(link).ok()?;
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let allowed = match provider {
        Cli::Codex => host == "auth.openai.com",
        Cli::Claude => matches!(host, "claude.ai" | "claude.com" | "platform.claude.com" | "console.anthropic.com"),
        Cli::Agent(AgentCli::Antigravity) => matches!(host, "accounts.google.com" | "antigravity.google"),
        Cli::Agent(AgentCli::Grok) | Cli::Cloud(Cloud::Xai) => matches!(host, "auth.x.ai" | "accounts.x.ai" | "grok.com"),
        Cli::Agent(AgentCli::Muse) => matches!(host, "auth.meta.com" | "dev.meta.ai" | "www.meta.ai" | "www.meta.com" | "meta.com"),
        Cli::Copilot => host == "github.com" && url.path() == "/login/device",
        _ => false,
    };
    allowed.then(|| SignInStep::Link(url.into()))
}

const FAILED: &str = "Sign-in didn't finish. Try again or check that your provider is up to date.";

async fn run_login(
    mut cmd: tokio::process::Command, provider: &Cli, key: Option<String>,
    progress: impl Fn(SignInStep), mut active: tokio::sync::watch::Receiver<bool>,
) -> Result<bool, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    // The sheet may have closed before the listener was registered. Wait for its confirmation.
    tokio::time::timeout(Duration::from_secs(10), active.changed()).await.map_err(|_| FAILED)?.map_err(|_| FAILED)?;
    if !*active.borrow_and_update() {
        return Ok(false);
    }
    let mut child = cmd.process_group(0).spawn().map_err(|_| "Couldn't start sign-in. Check that the provider is installed.")?;
    let mut stdout = BufReader::new(child.stdout.take().ok_or(FAILED)?).lines();
    let mut stderr = BufReader::new(child.stderr.take().ok_or(FAILED)?).lines();
    let mut input = child.stdin.take().ok_or(FAILED)?;
    let with_key = key.is_some();
    let mut key = key;
    let mut sent = false;
    let mut device_ok = false;
    let mut muse_code = false;
    let timeout = tokio::time::sleep(Duration::from_secs(if with_key { 30 } else { 300 }));
    tokio::pin!(timeout);
    let mut out = true;
    let mut err = true;
    let result = loop {
        let line = tokio::select! {
            biased;
            _ = active.changed() => break Ok(false),
            _ = &mut timeout => break Err("Sign-in timed out. Try again.".into()),
            line = stdout.next_line(), if out => { out = matches!(line, Ok(Some(_))); line }
            line = stderr.next_line(), if err => { err = matches!(line, Ok(Some(_))); line }
            status = child.wait(), if !out && !err => {
                let complete = if with_key { sent } else if matches!(provider, Cli::Copilot | Cli::Cloud(_)) { device_ok } else { true };
                return if complete && status.is_ok_and(|s| s.success()) { Ok(true) } else { Err(FAILED.into()) };
            }
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => continue,
            Err(_) => break Err(FAILED.into()),
        };
        if with_key {
            if !sent && line.contains("Enter your API key") {
                let mut bytes = key.take().ok_or(FAILED)?.into_bytes();
                bytes.push(b'\r');
                if input.write_all(&bytes).await.is_err() { break Err(FAILED.into()); }
                sent = true;
            }
            continue;
        }
        if matches!(provider, Cli::Copilot) && !sent && line.contains("● GitHub.com") {
            if input.write_all(b"\r").await.is_err() { break Err(FAILED.into()); }
            sent = true;
        }
        device_ok |= line.contains("Login successful");
        if matches!(provider, Cli::Agent(AgentCli::Muse)) {
            let prompt = line.trim().to_ascii_lowercase();
            if muse_code {
                muse_code = false;
                if let Some(code) = device_code(&line) {
                    progress(code);
                    continue;
                }
            }
            muse_code = prompt.ends_with("confirm this code matches:") || prompt.ends_with("enter this code:");
        }
        if let Some(step) = sign_in_step(provider, &line) {
            progress(step);
        }
    };
    if let Some(pid) = child.id() {
        // SAFETY: this unreaped child leads the private process group created above.
        unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
    }
    let _ = child.wait().await;
    result
}

#[tauri::command]
pub(crate) async fn open_sign_in(app: AppHandle, provider: Cli, key: Option<String>, progress: tauri::ipc::Channel<SignInStep>) -> Result<bool, String> {
    use tauri::Listener;
    use tauri_plugin_opener::OpenerExt;
    let (program, args) = login(&provider, key.as_deref())?;
    let home = crate::home()?;
    let mut cmd = command(program, &home.to_string_lossy());
    cmd.args(args).env("NO_COLOR", "1");
    let report = |step: SignInStep| {
        if let SignInStep::Link(link) = &step {
            // Device flows print a URL when running without a terminal.
            if matches!(provider, Cli::Copilot | Cli::Cloud(_) | Cli::Agent(AgentCli::Muse)) {
                let _ = app.opener().open_url(link, None::<&str>);
            }
        }
        let _ = progress.send(step);
    };
    let (control, active) = tokio::sync::watch::channel(false);
    let listener = app.listen(format!("sign_in_{}", progress.id()), move |event| {
        let _ = control.send(event.payload() == "true");
    });
    let result = if progress.send(SignInStep::Ready).is_ok() {
        run_login(cmd, &provider, key, report, active).await
    } else {
        Ok(false)
    };
    app.unlisten(listener);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_only_the_official_installers() {
        assert_eq!(install_script(&Cli::Claude), "set -o pipefail; curl -fsSL https://claude.ai/install.sh | bash");
        let codex = install_script(&Cli::Codex);
        assert!(codex.contains("brew install --cask codex") && codex.contains("npm install -g @openai/codex"));
        assert!(codex.contains("exit 127"), "says what to install when neither package manager is there");
    }

    #[test]
    fn sign_in_accepts_only_known_providers_and_single_line_keys() {
        assert!(serde_json::from_str::<Cli>(r#""google;echo""#).is_err());
        let google: Cli = serde_json::from_str(r#""google""#).unwrap();
        assert_eq!(login(&google, Some("dummy")).unwrap(), ("opencode", vec!["auth", "login", "--pure", "--provider", "google"]));
        assert!(login(&google, Some("line\nline")).is_err());
        assert!(login(&Cli::Codex, Some("dummy")).is_err());
        assert_eq!(login(&Cli::Claude, None).unwrap(), ("claude", vec!["auth", "login"]));
        assert_eq!(login(&Cli::Agent(AgentCli::Antigravity), None).unwrap(), ("agy", vec!["login"]));
    }

    #[test]
    fn sends_only_provider_links_and_device_codes() {
        let url = "https://auth.openai.com/oauth/authorize?state=example";
        assert_eq!(sign_in_step(&Cli::Codex, &format!("  {url}\x1b[0m")), Some(SignInStep::Link(url.into())));
        assert_eq!(sign_in_step(&Cli::Codex, "https://auth.openai.com.evil.test/login"), None);
        assert_eq!(sign_in_step(&Cli::Codex, "https://example.test@auth.openai.com/"), None);
        assert_eq!(sign_in_step(&Cli::Copilot, "Enter code: ABCD-1234"), Some(SignInStep::Code("ABCD-1234".into())));
        assert_eq!(sign_in_step(&Cli::Claude, "Error: private sign-in details"), None);
    }

    fn fake_login(script: &str) -> tokio::process::Command {
        let mut cmd = command("/bin/bash", "/");
        cmd.args(["-c", script]);
        cmd
    }

    fn confirmed() -> (tokio::sync::watch::Sender<bool>, tokio::sync::watch::Receiver<bool>) {
        let (control, active) = tokio::sync::watch::channel(false);
        control.send(true).unwrap();
        (control, active)
    }

    #[tokio::test]
    async fn a_sheet_closed_before_confirmation_never_starts_the_cli() {
        let (control, active) = tokio::sync::watch::channel(false);
        control.send(false).unwrap();
        let cmd = command("/no-such-provider", "/");
        assert_eq!(run_login(cmd, &Cli::Codex, None, |_| panic!(), active).await, Ok(false));
    }

    #[tokio::test]
    async fn login_waits_for_the_cli_and_cancels_a_pending_browser() {
        let (control, active) = confirmed();
        let cmd = fake_login("echo 'https://auth.openai.com/oauth/authorize?state=example' >&2; exec sleep 60");
        let report = |step| {
            assert!(matches!(step, SignInStep::Link(_)));
            control.send(false).unwrap();
        };
        let result = tokio::time::timeout(Duration::from_secs(3), run_login(cmd, &Cli::Codex, None, report, active)).await;
        assert_eq!(result.unwrap(), Ok(false));

        let (_control, active) = confirmed();
        let cmd = fake_login("echo 'private output'; exit 1");
        assert_eq!(run_login(cmd, &Cli::Claude, None, |_| panic!(), active).await, Err(FAILED.into()));
    }

    #[tokio::test]
    async fn passes_keys_only_to_the_opencode_prompt() {
        let (_control, active) = confirmed();
        let cmd = fake_login(r#"echo '◆  Enter your API key'; read -r -d $'\r' key; test "$key" = dummy"#);
        let result = run_login(cmd, &Cli::Cloud(Cloud::Google), Some("dummy".into()), |_| panic!(), active).await;
        assert_eq!(result, Ok(true));
        let cmd = fake_login("echo 'Different prompt'");
        let (_control, active) = confirmed();
        assert!(run_login(cmd, &Cli::Cloud(Cloud::Google), Some("dummy".into()), |_| panic!(), active).await.is_err());
    }

    #[tokio::test]
    async fn muse_prints_its_code_on_the_line_after_the_prompt() {
        let cmd = fake_login("echo 'https://auth.meta.com/device'; echo 'Confirm this code matches:'; echo '  ABCD-1234'; echo 'private'");
        let (_control, active) = confirmed();
        let steps = std::cell::RefCell::new(Vec::new());
        let result = run_login(cmd, &Cli::Agent(AgentCli::Muse), None, |step| steps.borrow_mut().push(step), active).await;
        assert_eq!(result, Ok(true));
        assert_eq!(steps.into_inner(), [SignInStep::Link("https://auth.meta.com/device".into()), SignInStep::Code("ABCD-1234".into())]);
    }

    #[tokio::test]
    async fn only_reports_a_successful_device_login_after_approval() {
        for (message, success) in [("Login successful", true), ("Failed to authorize", false)] {
            let cmd = fake_login(&format!("echo '│  ● GitHub.com (Public)'; read -r -d $'\\r'; echo 'Enter code: ABCD-1234'; echo '{message}'"));
            let (_control, active) = confirmed();
            let report = |step| assert_eq!(step, SignInStep::Code("ABCD-1234".into()));
            assert_eq!(run_login(cmd, &Cli::Copilot, None, report, active).await.is_ok(), success);
        }
    }

    #[test]
    fn a_failed_download_fails_the_install() {
        // The same pipeline with curl replaced by a failing command.
        let script = install_script(&Cli::Claude).replace("curl -fsSL https://claude.ai/install.sh", "false");
        let status = std::process::Command::new("/bin/bash").args(["-c", &script]).status().unwrap();
        assert!(!status.success());
    }

    #[test]
    fn keeps_the_end_of_the_output() {
        assert_eq!(tail("a\n\nb\nc  \nd\n", 2), "c\nd");
        assert_eq!(tail("only", 6), "only");
        assert_eq!(tail("", 6), "");
    }
}
