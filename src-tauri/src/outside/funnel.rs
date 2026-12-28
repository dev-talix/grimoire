//! A public https address for the outside-agents server, through Tailscale Funnel. Cloud apps like Grok
//! Bot can't reach this Mac any other way. Funnel sends one port of the Mac's own ts.net name to one
//! local address. Other programs may serve ports of that name too, and Funnel would make a private one
//! public, so Grimoire only takes a port nothing uses, and only ever changes the one that points at it.

use crate::link::{BoxFuture, NoCli, Ran};
use serde_json::Value;
use std::time::Duration;

/// The ports Funnel may listen on.
const PORTS: [u16; 3] = [443, 8443, 10000];
const READ_WAIT: Duration = Duration::from_secs(5);
/// Without Funnel allowed on the tailnet, the CLI prints a link and waits, so this can't be long.
const CHANGE_WAIT: Duration = Duration::from_secs(20);

/// Tailscale's CLI: the app's own, or a fake in tests.
pub trait Tailscale: Send + Sync {
    fn run<'a>(&'a self, args: &'a [&'a str], wait: Duration) -> BoxFuture<'a, Result<Ran, NoCli>>;
}

pub struct Cli;

impl Tailscale for Cli {
    fn run<'a>(&'a self, args: &'a [&'a str], wait: Duration) -> BoxFuture<'a, Result<Ran, NoCli>> {
        Box::pin(crate::link::run_tailscale(args, wait))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub text: String,
    /// Tailscale's page for turning Funnel on, when that's what is missing.
    pub link: Option<String>,
}

fn problem(text: impl Into<String>) -> Problem {
    Problem { text: text.into(), link: None }
}

const NO_CLI: &str = "Install the Tailscale app on this Mac to get a public address.";

async fn read(tailscale: &dyn Tailscale, args: &[&str]) -> Result<Value, Problem> {
    let ran = tailscale.run(args, READ_WAIT).await.map_err(|NoCli| problem(NO_CLI))?;
    // Unreadable settings must never pass for empty ones: that would take a port already in use.
    let read = ran.ok.then(|| serde_json::from_str::<Value>(&ran.out).ok()).flatten().filter(Value::is_object);
    read.ok_or_else(|| problem("Tailscale didn't answer. Check that it's running and signed in on this Mac."))
}

/// This Mac's ts.net name.
fn own_name(status: &Value) -> Option<String> {
    let name = status["Self"]["DNSName"].as_str()?.trim_end_matches('.').to_ascii_lowercase();
    (status["BackendState"] == "Running" && name.ends_with(".ts.net")).then_some(name)
}

/// The settings `tailscale serve` keeps, and those of each `serve` still running in a terminal.
fn layers(config: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(config).chain(config["Foreground"].as_object().into_iter().flat_map(|sessions| sessions.values()))
}

fn taken(config: &Value, port: u16) -> bool {
    layers(config).any(|layer| {
        let web = layer["Web"].as_object();
        layer["TCP"].get(port.to_string()).is_some() || web.is_some_and(|web| web.keys().any(|host| host.ends_with(&format!(":{port}"))))
    })
}

/// Whether `port` sends everything to `target`, and nothing else is served there.
fn ours(config: &Value, name: &str, port: u16, target: &str) -> bool {
    let handlers = config["Web"][format!("{name}:{port}")]["Handlers"].as_object();
    handlers.is_some_and(|handlers| handlers.len() == 1 && handlers.get("/").is_some_and(|root| root["Proxy"] == target))
}

fn origin(name: &str, port: u16) -> String {
    if port == 443 { format!("https://{name}") } else { format!("https://{name}:{port}") }
}

/// The first line of what a failed command said, for the person.
fn said(ran: &Ran) -> String {
    let line = ran.err.lines().chain(ran.out.lines()).map(str::trim).find(|line| !line.is_empty());
    line.map_or_else(|| "Tailscale didn't say why.".into(), |line| line.chars().take(300).collect())
}

fn enable_link(ran: &Ran) -> Option<String> {
    let mut words = ran.out.split_whitespace().chain(ran.err.split_whitespace());
    words.find(|word| word.starts_with("https://login.tailscale.com/")).map(String::from)
}

/// After checking the port, tell the caller whether it's already public before making any change.
pub async fn open(tailscale: &dyn Tailscale, target: &str, claim: impl FnOnce(bool) -> Result<(), String>) -> Result<String, Problem> {
    let status = read(tailscale, &["status", "--json"]).await?;
    let name = own_name(&status).ok_or_else(|| problem("Connect Tailscale on this Mac, with MagicDNS on, to get a public address."))?;
    let config = read(tailscale, &["serve", "status", "--json"]).await?;
    let mine = PORTS.into_iter().find(|port| ours(&config, &name, *port, target));
    let port = mine.or_else(|| PORTS.into_iter().find(|port| !taken(&config, *port)));
    let port = port.ok_or_else(|| problem("Tailscale allows public addresses on ports 443, 8443 and 10000, and this Mac already uses all three. Free one with tailscale serve, then try again."))?;
    let active = mine.is_some() && config["AllowFunnel"][format!("{name}:{port}")] == true;
    claim(active).map_err(problem)?;
    if active {
        return Ok(origin(&name, port));
    }
    let ran = tailscale.run(&["funnel", "--bg", &format!("--https={port}"), target], CHANGE_WAIT).await.map_err(|NoCli| problem(NO_CLI))?;
    if ran.ok {
        return Ok(origin(&name, port));
    }
    Err(match enable_link(&ran) {
        Some(link) => Problem { text: "Tailscale Funnel is off for this Mac. Turn it on in Tailscale, and Grimoire picks it up within a minute.".into(), link: Some(link) },
        None => problem(format!("Tailscale couldn't open a public address: {}", said(&ran))),
    })
}

/// Closes the public port that goes to `target`, if there is one.
pub async fn close(tailscale: &dyn Tailscale, target: &str) -> Result<(), Problem> {
    let status = read(tailscale, &["status", "--json"]).await?;
    let Some(name) = own_name(&status) else { return Err(problem("Tailscale isn't connected, so the public address couldn't be closed. Grimoire tries again every minute.")) };
    let config = read(tailscale, &["serve", "status", "--json"]).await?;
    for port in PORTS.into_iter().filter(|port| ours(&config, &name, *port, target)) {
        let ran = tailscale.run(&["funnel", &format!("--https={port}"), "off"], CHANGE_WAIT).await.map_err(|NoCli| problem(NO_CLI))?;
        if !ran.ok {
            return Err(problem(format!("Tailscale couldn't close the public address: {}", said(&ran))));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    pub const TARGET: &str = "http://127.0.0.1:47623";
    const NAME: &str = "studio.tail1234.ts.net";

    /// A Tailscale that remembers its serve settings and every command that would change them.
    pub struct Fake {
        pub config: Mutex<Value>,
        pub changes: Mutex<Vec<String>>,
        /// What `funnel` prints instead of working.
        pub refuses: Option<&'static str>,
        /// `funnel` never finishes, as when Funnel is off and the CLI waits for it.
        pub hangs: bool,
        pub running: bool,
    }

    impl Fake {
        pub fn new(config: Value) -> Self {
            Fake { config: Mutex::new(config), changes: Mutex::default(), refuses: None, hangs: false, running: true }
        }
    }

    impl Tailscale for Fake {
        fn run<'a>(&'a self, args: &'a [&'a str], _wait: Duration) -> BoxFuture<'a, Result<Ran, NoCli>> {
            let ok = |out: String| Ran { ok: true, out, err: String::new() };
            if self.hangs && args.contains(&"--bg") {
                self.changes.lock().unwrap().push(args.join(" "));
                return Box::pin(std::future::pending());
            }
            let ran = match args {
                ["status", "--json"] => ok(json!({ "BackendState": if self.running { "Running" } else { "Stopped" }, "Self": { "DNSName": format!("{NAME}.") } }).to_string()),
                ["serve", "status", "--json"] => ok(self.config.lock().unwrap().to_string()),
                _ => {
                    self.changes.lock().unwrap().push(args.join(" "));
                    let mut config = self.config.lock().unwrap();
                    match (args, self.refuses) {
                        (_, Some(text)) => Ran { ok: false, out: text.into(), err: String::new() },
                        (["funnel", "--bg", port, target], None) => {
                            let port = port.trim_start_matches("--https=");
                            config["TCP"][port] = json!({ "HTTPS": true });
                            config["Web"][format!("{NAME}:{port}")] = json!({ "Handlers": { "/": { "Proxy": target } } });
                            config["AllowFunnel"][format!("{NAME}:{port}")] = json!(true);
                            ok(String::new())
                        }
                        (["funnel", port, "off"], None) => {
                            let port = port.trim_start_matches("--https=");
                            config["TCP"].as_object_mut().unwrap().remove(port);
                            config["Web"].as_object_mut().unwrap().remove(&format!("{NAME}:{port}"));
                            ok(String::new())
                        }
                        _ => panic!("unexpected {args:?}"),
                    }
                }
            };
            Box::pin(async { Ok(ran) })
        }
    }

    fn serving(ports: &[u16]) -> Value {
        let mut config = json!({ "TCP": {}, "Web": {} });
        for port in ports {
            config["TCP"][port.to_string()] = json!({ "HTTPS": true });
            config["Web"][format!("{NAME}:{port}")] = json!({ "Handlers": { "/": { "Proxy": "http://127.0.0.1:3773" } } });
        }
        config
    }

    #[tokio::test]
    async fn never_makes_someone_elses_port_public() {
        for (used, wanted) in [(vec![], "https://studio.tail1234.ts.net"), (vec![443], "https://studio.tail1234.ts.net:8443"), (vec![443, 8443], "https://studio.tail1234.ts.net:10000")] {
            let before = serving(&used);
            let tailscale = Fake::new(before.clone());
            assert_eq!(open(&tailscale, TARGET, |_| Ok(())).await.unwrap(), wanted);
            // A second look finds the same port and changes nothing.
            assert_eq!(open(&tailscale, TARGET, |_| Ok(())).await.unwrap(), wanted);
            assert_eq!(tailscale.changes.lock().unwrap().len(), 1);
            close(&tailscale, TARGET).await.unwrap();
            let after = tailscale.config.lock().unwrap().clone();
            assert_eq!((&after["TCP"], &after["Web"]), (&before["TCP"], &before["Web"]), "other ports are as they were");
        }
        let full = Fake::new(serving(&[443, 8443, 10000]));
        assert!(open(&full, TARGET, |_| Ok(())).await.unwrap_err().text.contains("already uses all three"));
        close(&full, TARGET).await.unwrap();
        assert!(full.changes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_port_served_from_a_terminal_is_taken() {
        let config = json!({ "Foreground": { "session": serving(&[443]) }, "TCP": { "8443": { "TCPForward": "127.0.0.1:22" } } });
        assert_eq!(open(&Fake::new(config), TARGET, |_| Ok(())).await.unwrap(), "https://studio.tail1234.ts.net:10000");
    }

    #[tokio::test]
    async fn unreadable_settings_change_nothing() {
        for config in [json!("not settings"), json!(null)] {
            let tailscale = Fake::new(config);
            assert!(open(&tailscale, TARGET, |_| Ok(())).await.is_err() && close(&tailscale, TARGET).await.is_err());
            assert!(tailscale.changes.lock().unwrap().is_empty());
        }
        let stopped = Fake { running: false, ..Fake::new(json!({})) };
        assert!(open(&stopped, TARGET, |_| Ok(())).await.is_err() && close(&stopped, TARGET).await.is_err());
        assert!(stopped.changes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn says_how_to_turn_funnel_on() {
        let off = Fake { refuses: Some("Funnel is not enabled on your tailnet.\nTo enable, visit:\n\n\thttps://login.tailscale.com/f/funnel?node=n1\n"), ..Fake::new(json!({})) };
        assert_eq!(open(&off, TARGET, |_| Ok(())).await.unwrap_err().link.as_deref(), Some("https://login.tailscale.com/f/funnel?node=n1"));
        let other = Fake { refuses: Some("visit https://evil.example/f/funnel"), ..Fake::new(json!({})) };
        assert_eq!(open(&other, TARGET, |_| Ok(())).await.unwrap_err().link, None);
    }
}
