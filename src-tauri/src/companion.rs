//! The phone companion serves native apps over pinned LAN HTTPS or Tailscale. The browser
//! companion stays on Tailscale. Both routes share pairing codes, Keychain tokens and revocation.
//! Linked Mac chat and brief access each require a separate grant for this phone.

mod lan;
pub mod mcp;
pub(crate) mod push;

use crate::approvals::{Decision, Request};
use crate::db::{now_ms, Db, Message};
use crate::drafts::{Draft, Edits};
use crate::http;
use crate::link::{self, BoxFuture, EventLog};
use crate::vault::SecretStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
#[cfg(test)]
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;
use tokio::time::Instant;

pub const PORT: u16 = 47621;
const BODY_LIMIT: usize = 128 * 1024;
/// The largest file a phone may attach, after decoding.
const MAX_ATTACHMENT_BYTES: usize = 4 * 1024 * 1024;
/// A message with a file: the file in base64, which is a third larger, plus the text.
const UPLOAD_LIMIT: usize = 6 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// A paired phone on a slow connection gets this long to send a message with a file.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const BIND_RETRY: Duration = Duration::from_secs(60);
/// Each phone holds a long poll and makes a request now and then.
const MAX_CONNECTIONS: usize = 32;
const MAX_PHONES: usize = 10;
const MAX_TEXT_CHARS: usize = 20_000;
const LOCAL: &str = "companion_local";
/// The setting that lists paired phones. Their tokens are in the Keychain.
const PHONES: &str = "companion_phones";
/// The setting that lists hashes of removed phones' tokens, newest last.
const REMOVED: &str = "companion_removed";
const REMOVED_KEPT: usize = 50;
const UNPAIRED: &str = "This phone isn't paired. Pair it again from Grimoire's settings on your Mac.";
/// How stale a phone's last-seen time may get before it's saved again.
const SEEN_EVERY_MS: i64 = 60_000;
const CHANGED: &str = "companion_changed";
const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// What a paired phone may do here. The app runs it through the runtime and the approval gate.
pub trait Actions: Send + Sync {
    fn busy(&self) -> Vec<String>;
    fn summon(&self, _input: link::NewFamiliar, _peer: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("Familiars can't be summoned from here.".into()) })
    }
    fn send(&self, agent_id: &str, text: String, source: &str) -> Result<Message, String>;
    /// Sends a message with staged files, as the composer does.
    fn send_with(&self, _agent_id: &str, _text: String, _source: &str, _staged: crate::attachments::Staged) -> Result<Message, String> {
        Err("Attachments can't be sent from here.".into())
    }
    /// Warms a familiar ahead of a voice call's first turn.
    fn start_call(&self, _agent_id: &str) {}
    /// Sends what the person said on a voice call.
    fn send_call(&self, _agent_id: &str, _text: String, _source: &str) -> Result<Message, String> {
        Err("Calls can't be made from here.".into())
    }
    /// Whether the person on a call hears the reply to their message. If not, it goes in the chat.
    fn heard(&self, _agent_id: &str, _message_id: i64, _heard: bool) {}
    /// Stops the familiar's current turn and drops the messages queued behind it.
    fn stop(&self, _agent_id: &str) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("Familiars can't be stopped from here.".into()) })
    }
    /// The models a provider lists, as the Mac's model picker shows them.
    fn models(&self, _provider: &crate::db::Provider) -> BoxFuture<'_, Result<Vec<crate::providers::ModelOption>, String>> {
        Box::pin(async { Err("Models can't be listed from here.".into()) })
    }
    /// Saves a familiar's model and effort and keeps its other settings.
    fn set_model(&self, _agent_id: &str, _model: String, _effort: Option<String>) -> BoxFuture<'_, Result<crate::db::Agent, String>> {
        Box::pin(async { Err("Models can't be changed from here.".into()) })
    }
    fn approvals(&self) -> Vec<Request>;
    fn answer_approval(&self, id: &str, decision: Decision) -> Result<(), String>;
    /// Answers an open question. The question names the familiar that asked.
    fn answer_question(&self, id: &str, answer: &str) -> Result<(), String>;
    fn dismiss_question(&self, id: &str) -> Result<(), String>;
    /// Marks a draft sent, with edits, or discarded. The draft names the familiar that wrote it.
    fn close_draft(&self, id: &str, sent: bool, edits: Option<Edits>) -> Result<Draft, String>;
    /// The phone list or the server's state changed, for the settings page.
    fn changed(&self);
}

/// Where the server may listen and whom it lets in: Tailscale through the link, a fake in tests.
pub trait Network: Send + Sync {
    /// This Mac's tailnet addresses, or None when Tailscale's CLI isn't found.
    fn addresses(&self) -> BoxFuture<'_, Option<Vec<IpAddr>>>;
    /// Whether `ip` is a peer on the tailnet.
    fn trusts(&self, ip: IpAddr) -> BoxFuture<'_, bool>;
}

/// The built phone app: Tauri's embedded assets, or a map in tests.
pub trait Assets: Send + Sync {
    /// The bytes and media type of a file in the built frontend, like "phone.html".
    fn get(&self, path: &str) -> Option<(Vec<u8>, String)>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_seen: Option<i64>,
    #[serde(default)]
    pub share_brief: bool,
    #[serde(default)]
    pub linked_chat: bool,
    #[serde(default)]
    pub summon: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    pub lan: Option<lan::Route>,
    pub code: String,
    /// Milliseconds since the epoch.
    pub expires_at: i64,
    /// Addresses to open on the phone, like http://100.101.102.103:47621.
    pub urls: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStatus {
    pub lan: Option<lan::Route>,
    pub local_enabled: bool,
    /// When the live pairing code runs out, in milliseconds since the epoch.
    pub pairing_expires_at: Option<i64>,
    /// How an agent starts `grimoire mcp`, while the person has it on.
    pub mcp_command: Option<String>,
    pub listening: bool,
    pub urls: Vec<String>,
    pub error: Option<String>,
    pub phones: Vec<Phone>,
}

struct Pairing {
    code: String,
    expires: Instant,
    expires_at: i64,
    misses: u8,
}

#[derive(Default)]
struct Server {
    lan: Option<lan::Route>,
    urls: Vec<String>,
    error: Option<String>,
    /// This Mac's own tailnet addresses, which may also open the app.
    own: Vec<IpAddr>,
}

pub struct Companion {
    db: Arc<Db>,
    secrets: Arc<dyn SecretStore>,
    actions: Arc<dyn Actions>,
    network: Arc<dyn Network>,
    assets: Arc<dyn Assets>,
    mac: String,
    port: u16,
    /// The attachments folder in the app data folder. Files the phone sends are staged here.
    attachments: PathBuf,
    events: EventLog,
    pairing: Mutex<Option<Pairing>>,
    pair_tries: Mutex<VecDeque<Instant>>,
    /// Each phone's token, by phone id.
    tokens: Mutex<HashMap<String, String>>,
    /// Held while the phone list is read, changed, and saved, so two changes can't undo each other.
    phones_lock: Mutex<()>,
    server: Mutex<Server>,
    local: tokio::sync::Mutex<lan::Local>,
    /// Each address's server and the URL it answers at.
    bound: tokio::sync::Mutex<HashMap<IpAddr, (AbortHandle, String)>>,
    connections: Arc<Semaphore>,
    lan_connections: Arc<Semaphore>,
}

fn token_key(phone: &str) -> String {
    format!("companion:{phone}")
}

fn token_hash(token: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn error(text: &str) -> Value {
    json!({ "error": text })
}

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        413 => "413 Payload Too Large",
        429 => "429 Too Many Requests",
        _ => "500 Internal Server Error",
    }
}

fn url(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("http://{v4}:{port}"),
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
    }
}

fn mcp_command() -> String {
    let app = std::env::current_exe().map_or_else(|_| "grimoire".into(), |path| path.display().to_string());
    crate::remote::quote(&app) + " mcp"
}

/// The built file a path asks for. Only the app page and Vite's hashed assets, so a path can't
/// reach anything else in the frontend's folder.
fn asset_path(path: &str) -> Option<String> {
    if matches!(path, "/" | "/phone.html" | "/pair") {
        return Some("phone.html".into());
    }
    let file = path.strip_prefix("/assets/")?;
    let plain = !file.is_empty() && !file.starts_with('.') && file.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    plain.then(|| format!("assets/{file}"))
}

/// Whether a request's Host names this Mac the way a phone reaches it: a Tailscale address, a
/// MagicDNS name, or a short name. A web page that points its own domain at this Mac (DNS
/// rebinding) sends its domain, which has a dot and isn't under ts.net, so the API refuses it.
fn trusted_host(host: Option<&str>) -> bool {
    let Some(host) = host else { return false };
    let name = match host.strip_prefix('[') {
        Some(v6) => return v6.split_once(']').is_some_and(|(ip, _)| ip.parse::<std::net::Ipv6Addr>().is_ok()),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name.parse::<std::net::Ipv4Addr>().is_ok() || name.ends_with(".ts.net") || (!name.is_empty() && !name.contains('.'))
}

/// A familiar as the phone lists it: no workspace, access, or session.
fn familiar_value(agent: &crate::db::Agent) -> Value {
    let model = if agent.provider == crate::db::Provider::Acp {
        agent.model.as_deref().and_then(|id| id.split_once('#').map(|(name, _)| name))
    } else {
        // A newly picked model shows before its first turn, as on the Mac.
        match (agent.model.as_deref(), agent.active_model.as_deref()) {
            (Some(model), Some(active)) if !active.contains(model) => Some(model),
            (model, active) => active.or(model),
        }
    };
    json!({
        "id": agent.id,
        "name": agent.name,
        "provider": agent.provider,
        "model": model,
        "acceptsFiles": !agent.provider.text_only() && agent.host.is_none(),
        "avatar": agent.avatar,
    })
}

fn linked_familiar(agent: &Value) -> Option<Value> {
    let id = agent["id"].as_str()?;
    link::parse_remote(id)?;
    Some(json!({
        "id": id, "name": agent["name"], "provider": agent["provider"],
        "model": agent["activeModel"].as_str().or_else(|| agent["model"].as_str()),
        "avatar": agent["avatar"], "acceptsFiles": false,
        "home": {"name": agent["home"]["name"], "online": agent["home"]["online"] == true}
    }))
}

fn linked_message(value: &Value) -> Value {
    json!({
        "id": value["id"], "agentId": value["agentId"], "text": value["text"], "role": value["role"],
        "status": value["status"], "source": value["source"], "createdAt": value["createdAt"], "updatedAt": value["updatedAt"]
    })
}

/// An inbox item as the phone shows it. Always allow is a lasting grant, so it stays on the Mac.
fn phone_item(mut item: crate::inbox::InboxItem) -> crate::inbox::InboxItem {
    item.options.retain(|o| o.value != "always");
    item
}

/// A message as the phone shows it. Each attachment keeps its name, kind, and size; its path on this
/// Mac stays here.
fn phone_message(mut value: Value) -> Value {
    if let Some(list) = value.as_object_mut().and_then(|fields| fields.remove("attachments")) {
        let list: Vec<Value> = list.as_array().into_iter().flatten().map(|a| json!({ "name": a["name"], "kind": a["kind"], "size": a["size"] })).collect();
        value["attachments"] = Value::Array(list);
    }
    value
}

fn health(head: &http::Head) -> bool {
    head.method == "GET" && head.path == "/api/health"
}

/// Whether a request may carry a body past `BODY_LIMIT`: a message to a familiar, which may hold a file.
fn upload_route(head: &http::Head) -> bool {
    head.method == "POST" && matches!(head.path.strip_prefix("/api/").map(|p| p.split('/').collect::<Vec<_>>()).as_deref(), Some(["familiars", _, "messages"]))
}

/// A file sent as standard base64 with padding, like `aGVsbG8=`, with no `data:` prefix.
fn decode_file(data: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let too_big = || "Attach a file up to 4 MB.".to_string();
    if data.len() > MAX_ATTACHMENT_BYTES.div_ceil(3) * 4 {
        return Err(too_big());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| "Send the file as plain base64, without a data: prefix.")?;
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(too_big());
    }
    Ok(bytes)
}

impl Companion {
    #[allow(clippy::too_many_arguments)]
    fn new(
        db: Arc<Db>,
        secrets: Arc<dyn SecretStore>,
        actions: Arc<dyn Actions>,
        network: Arc<dyn Network>,
        assets: Arc<dyn Assets>,
        mac: String,
        port: u16,
        attachments: PathBuf,
    ) -> Result<Arc<Self>, String> {
        let mut tokens = HashMap::new();
        let companion = Companion {
            db,
            secrets,
            actions,
            network,
            assets,
            mac,
            port,
            attachments,
            events: EventLog::new(),
            pairing: Mutex::new(None),
            pair_tries: Mutex::new(VecDeque::new()),
            tokens: Mutex::new(HashMap::new()),
            phones_lock: Mutex::new(()),
            server: Mutex::new(Server::default()),
            local: tokio::sync::Mutex::new(lan::Local::default()),
            bound: tokio::sync::Mutex::new(HashMap::new()),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            lan_connections: Arc::new(Semaphore::new(16)),
        };
        for phone in companion.phones()? {
            match companion.secrets.get(&token_key(&phone.id)) {
                Ok(Some(token)) => {
                    tokens.insert(phone.id, token);
                }
                _ => eprintln!("The Keychain has no token for the phone {}. Pair it again.", phone.name),
            }
        }
        *companion.tokens.lock().map_err(|_| "companion state poisoned")? = tokens;
        Ok(Arc::new(companion))
    }

    // ----- Phones -----

    pub fn phones(&self) -> Result<Vec<Phone>, String> {
        Ok(self.db.setting(PHONES)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    fn save_phones(&self, phones: &[Phone]) -> Result<(), String> {
        self.db.set_setting(PHONES, &serde_json::to_string(phones).map_err(|e| e.to_string())?)
    }

    fn share_brief(&self, id: &str, enabled: bool) -> Result<(), String> {
        self.update_phone(id, "today", |phone| phone.share_brief = enabled)
    }

    fn linked_chat(&self, id: &str) -> bool {
        self.phones().is_ok_and(|phones| phones.iter().any(|p| p.id == id && p.linked_chat))
    }

    fn update_phone(&self, id: &str, event: &str, change: impl FnOnce(&mut Phone)) -> Result<(), String> {
        {
            let _guard = self.phones_lock.lock().map_err(|_| "Phone list unavailable.")?;
            let mut phones = self.phones()?;
            let phone = phones.iter_mut().find(|p| p.id == id).ok_or("This phone is no longer paired.")?;
            change(phone);
            self.save_phones(&phones)?;
        }
        self.record(event, Value::Null);
        self.actions.changed();
        Ok(())
    }

    fn today(&self, id: &str) -> Result<Value, String> {
        let shared = self.phones()?.iter().any(|p| p.id == id && p.share_brief);
        let brief = if shared { crate::daily::phone_brief(&self.db, chrono::Local::now())? } else { Value::Null };
        Ok(json!({ "shared": shared, "brief": brief }))
    }

    fn has_phones(&self) -> bool {
        self.tokens.lock().is_ok_and(|t| !t.is_empty())
    }

    /// The phone a request's token belongs to.
    fn phone_for(&self, authorization: Option<&str>) -> Option<String> {
        let token = authorization?.strip_prefix("Bearer ")?.trim();
        let tokens = self.tokens.lock().ok()?;
        // Compare with every token so the time doesn't say which one matched.
        let mut found = None;
        for (id, expect) in tokens.iter() {
            if http::same_secret(expect, token) {
                found = Some(id.clone());
            }
        }
        found
    }

    fn removed_tokens(&self) -> Vec<String> {
        self.db.setting(REMOVED).ok().flatten().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// Keeps a removed phone's token, hashed, so `refusal` can tell that phone.
    fn remember_removed(&self, token: &str) -> Result<(), String> {
        let mut removed = self.removed_tokens();
        removed.push(token_hash(token));
        let old = removed.len().saturating_sub(REMOVED_KEPT);
        self.db.set_setting(REMOVED, &serde_json::to_string(&removed[old..]).map_err(|e| e.to_string())?)
    }

    /// What a request without a working token hears. A phone drops its pairing only on `removed`, since
    /// another copy of Grimoire, or one that can't read its Keychain, refuses every phone.
    fn refusal(&self, authorization: Option<&str>) -> Value {
        let mut body = error(UNPAIRED);
        let token = authorization.and_then(|a| a.strip_prefix("Bearer ")).map(|t| token_hash(t.trim()));
        if token.is_some_and(|token| self.removed_tokens().contains(&token)) {
            body["removed"] = Value::Bool(true);
        }
        body
    }

    fn mark_seen(&self, phone: &str) -> Option<String> {
        let _guard = self.phones_lock.lock().ok()?;
        let mut phones = self.phones().ok()?;
        let entry = phones.iter_mut().find(|p| p.id == phone)?;
        let name = entry.name.clone();
        let now = now_ms();
        if entry.last_seen.is_none_or(|seen| now - seen >= SEEN_EVERY_MS) {
            entry.last_seen = Some(now);
            let _ = self.save_phones(&phones);
        }
        Some(name)
    }

    /// Forgets a phone and its token. Its next request hears it was removed.
    pub async fn remove(self: &Arc<Self>, phone: &str) -> Result<(), String> {
        {
            let _guard = self.phones_lock.lock().map_err(|_| "companion state poisoned")?;
            // The token goes first, so the phone is locked out even if saving the list fails.
            let token = self.tokens.lock().map_err(|_| "companion state poisoned")?.remove(phone);
            // Not loaded if the Keychain couldn't be read when Grimoire started.
            let token = token.or_else(|| self.secrets.get(&token_key(phone)).ok().flatten());
            if let Some(Err(e)) = token.map(|token| self.remember_removed(&token)) {
                eprintln!("A removed phone won't be told it was removed: {e}");
            }
            let saved = self.phones().and_then(|phones| self.save_phones(&phones.into_iter().filter(|p| p.id != phone).collect::<Vec<_>>()));
            // Deleted either way: a row left by a failed save can't load a token that's gone.
            let deleted = self.secrets.delete(&token_key(phone));
            if self.secrets.delete(&push::key(phone)).is_err() {
                eprintln!("Could not remove a phone alert token from the Keychain.");
            }
            saved?;
            if let Err(e) = deleted {
                eprintln!("Couldn't delete a removed phone's token from the Keychain: {e}");
            }
        }
        self.actions.changed();
        self.rebind().await;
        Ok(())
    }

    // ----- Pairing -----

    /// Starts a pairing code, replacing any earlier one, and opens the port if it was closed.
    pub async fn start_pairing(self: &Arc<Self>) -> Result<PairingCode, String> {
        let code = link::new_code();
        let expires_at = now_ms() + link::CODE_TTL.as_millis() as i64;
        *self.pairing.lock().map_err(|_| "companion state poisoned")? =
            Some(Pairing { code: code.clone(), expires: Instant::now() + link::CODE_TTL, expires_at, misses: 0 });
        self.rebind().await;
        // Close the port once the code runs out, unless a phone paired or a newer code took over.
        let companion = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(link::CODE_TTL).await;
            companion.rebind().await;
        });
        let status = self.status()?;
        Ok(PairingCode { code, expires_at, urls: status.urls, lan: status.lan, error: status.error })
    }

    /// Drops the live code, and closes the port if no phone is paired.
    async fn cancel_pairing(self: &Arc<Self>) -> Result<(), String> {
        *self.pairing.lock().map_err(|_| "companion state poisoned")? = None;
        self.rebind().await;
        Ok(())
    }

    /// When the live pairing code runs out, if there is one.
    fn pairing_until(&self, now: Instant) -> Option<i64> {
        self.pairing.lock().ok()?.as_ref().filter(|p| now < p.expires).map(|p| p.expires_at)
    }

    fn pairing_live(&self, now: Instant) -> bool {
        self.pairing_until(now).is_some()
    }

    /// Whether `given` is the live code. A match uses it up, and so do too many misses.
    fn check_code(&self, given: &str, now: Instant) -> bool {
        let Ok(mut slot) = self.pairing.lock() else { return false };
        let Some(pairing) = slot.as_mut() else { return false };
        if now >= pairing.expires {
            *slot = None;
            return false;
        }
        if http::same_secret(&pairing.code, &link::normalize_code(given)) {
            *slot = None;
            return true;
        }
        pairing.misses += 1;
        if pairing.misses >= link::CODE_TRIES {
            *slot = None;
        }
        false
    }

    fn pair_allowed(&self, now: Instant) -> bool {
        let Ok(mut tries) = self.pair_tries.lock() else { return false };
        while tries.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
            tries.pop_front();
        }
        if tries.len() >= link::PAIR_PER_MINUTE {
            return false;
        }
        tries.push_back(now);
        true
    }

    fn pair(&self, body: &[u8], now: Instant) -> (u16, Value) {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Pair {
            code: String,
            name: String,
        }
        if !self.pair_allowed(now) {
            return (429, error("Too many pairing attempts. Wait a minute, then try again."));
        }
        let Ok(request) = serde_json::from_slice::<Pair>(body) else { return (400, error("Bad pairing request.")) };
        // Checked before the code, so a fixable mistake doesn't use it up.
        let Some(name) = link::clean_mac_name(&request.name) else { return (400, error("Give this phone a name.")) };
        let Ok(_guard) = self.phones_lock.lock() else { return (500, error("companion state poisoned")) };
        let mut phones = match self.phones() {
            Ok(phones) => phones,
            Err(e) => return (500, error(&e)),
        };
        if phones.len() >= MAX_PHONES {
            return (400, error("Grimoire already has 10 phones paired. Remove one in Settings first."));
        }
        if !self.check_code(&request.code, now) {
            return (403, error("That code didn't work. Start pairing again on your Mac if it expired."));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let token = link::new_token();
        if let Err(e) = self.secrets.set(&token_key(&id), &token) {
            return (500, error(&format!("Couldn't save the phone's token in the Keychain: {e}")));
        }
        phones.push(Phone { id: id.clone(), name, created_at: now_ms(), last_seen: Some(now_ms()), share_brief: false, linked_chat: false, summon: false });
        if let Err(e) = self.save_phones(&phones) {
            let _ = self.secrets.delete(&token_key(&id));
            return (500, error(&e));
        }
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.insert(id.clone(), token.clone());
        }
        self.actions.changed();
        (200, json!({ "token": token, "deviceId": id, "mac": self.mac }))
    }

    // ----- Events -----

    /// Notes an event for paired phones' long polls. Nothing is kept while no phone is paired.
    fn record(&self, kind: &str, payload: Value) {
        if self.has_phones() {
            self.events.push(kind, payload);
        }
    }

    async fn events(&self, phone: &str, query: &str) -> Value {
        let Some(after) = http::query_param(query, "after").and_then(|v| v.parse::<u64>().ok()) else {
            return json!({ "seq": self.events.head(), "epoch": self.events.epoch, "events": [], "reset": false });
        };
        let wait = http::query_param(query, "wait").and_then(|v| v.parse::<u64>().ok()).map_or(link::LONG_POLL, Duration::from_secs).min(link::LONG_POLL);
        let mut batch = self.events.wait(after, wait).await;
        // Evaluate the grant after waiting. A phone can lose access during a long poll.
        if !self.linked_chat(phone) {
            batch.events.retain(|event| !event["payload"]["agentId"].as_str().is_some_and(link::is_remote)
                && event["kind"] != "linked");
        }
        json!({ "seq": batch.seq, "epoch": self.events.epoch, "events": batch.events, "reset": batch.reset })
    }

    // ----- Serving -----

    pub fn status(&self) -> Result<CompanionStatus, String> {
        let server = self.server.lock().map_err(|_| "companion state poisoned")?;
        Ok(CompanionStatus {
            listening: !server.urls.is_empty() || server.lan.is_some(),
            urls: server.urls.clone(), lan: server.lan.clone(),
            local_enabled: self.db.setting(LOCAL)?.map_or_else(|| !self.has_phones(), |value| value == "on"), pairing_expires_at: self.pairing_until(Instant::now()),
            mcp_command: self.mcp_enabled()?.then(mcp_command),
            error: server.error.clone(), phones: self.phones()?,
        })
    }

    fn local_enabled(&self) -> Result<bool, String> {
        Ok(self.db.setting(LOCAL)?.as_deref() == Some("on"))
    }

    fn mcp_enabled(&self) -> Result<bool, String> {
        Ok(self.db.setting(mcp::ENABLED)?.as_deref() == Some("on"))
    }

    fn set_mcp(&self, enabled: bool) -> Result<(), String> {
        self.db.set_setting(mcp::ENABLED, if enabled { "on" } else { "off" })
    }

    async fn set_local(self: &Arc<Self>, enabled: bool) -> Result<(), String> {
        self.db.set_setting(LOCAL, if enabled { "on" } else { "off" })?;
        self.rebind().await;
        self.actions.changed();
        Ok(())
    }

    async fn trusts(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        let own = self.server.lock().is_ok_and(|s| s.own.contains(&ip));
        own || self.network.trusts(ip).await
    }

    /// Keep both listeners open while paired or pairing. Refresh when the Mac changes networks.
    /// Boxed, since serving a phone's unpair comes back here.
    fn rebind(self: &Arc<Self>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let mut bound = self.bound.lock().await;
            let wanted = self.has_phones() || self.pairing_live(Instant::now());
            let local_enabled = wanted && self.local_enabled().unwrap_or(false);
            let local = self.local.lock().await.refresh(self, local_enabled).await;
            let (lan, local_error) = match local {
                Ok(route) => (route, None),
                Err(e) => (None, Some(e)),
            };
            let checked = if wanted { self.network.addresses().await } else { Some(Vec::new()) };
            let found = checked.clone().unwrap_or_default();
            bound.retain(|ip, (server, _)| {
                let keep = found.contains(ip);
                if !keep {
                    server.abort();
                }
                keep
            });
            let mut failures = Vec::new();
            for ip in &found {
                if bound.contains_key(ip) {
                    continue;
                }
                match TcpListener::bind((*ip, self.port)).await {
                    Ok(listener) => {
                        // Tests bind port 0 and get whatever the system picks.
                        let port = listener.local_addr().map_or(self.port, |a| a.port());
                        bound.insert(*ip, (tokio::spawn(self.clone().serve(listener)).abort_handle(), url(*ip, port)));
                    }
                    Err(e) => failures.push(format!("{ip}: {e}")),
                }
            }
            // IPv4 first: it's the one people type.
            let mut urls: Vec<String> = bound.values().map(|(_, u)| u.clone()).collect();
            urls.sort_by_key(|u| (u.contains('['), u.clone()));
            let error = if !wanted || lan.is_some() {
                None
            } else if let Some(detail) = local_error {
                Some(detail)
            } else if found.is_empty() && !local_enabled {
                Some("Connect Tailscale on this Mac or turn on Local network to pair over Wi-Fi.".into())
            } else if checked.is_none() {
                Some("No local network is available. Join Wi-Fi or install Tailscale on this Mac.".into())
            } else if found.is_empty() {
                Some("Join Wi-Fi or connect Tailscale on this Mac. Grimoire checks again every minute.".to_string())
            } else if !failures.is_empty() {
                Some(format!("Grimoire couldn't listen on port {} at {}.", self.port, failures.join(", ")))
            } else {
                None
            };
            let changed = match self.server.lock() {
                Ok(mut server) => {
                    let changed = server.urls != urls || server.error != error || server.lan != lan;
                    server.lan = lan;
                    server.urls = urls;
                    server.error = error;
                    server.own = found;
                    changed
                }
                Err(_) => false,
            };
            if changed {
                self.actions.changed();
            }
        })
    }

    async fn listen(self: Arc<Self>) {
        loop {
            self.rebind().await;
            tokio::time::sleep(BIND_RETRY).await;
        }
    }

    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let (stream, from) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let Ok(permit) = self.connections.clone().try_acquire_owned() else { continue };
            let companion = self.clone();
            tokio::spawn(async move {
                if companion.trusts(from.ip()).await {
                    companion.answer(stream, None).await;
                }
                drop(permit);
            });
        }
    }

    async fn answer<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(self: &Arc<Self>, mut stream: S, local_host: Option<&str>) {
        let deadline = Mutex::new(Instant::now() + READ_TIMEOUT);
        // The page and pairing are open to the tailnet; the rest of the API needs a token before its
        // body is read. Only a paired phone's message may be large, and it gets longer to arrive.
        let refusal = Mutex::new(None);
        let gate = |head: &http::Head| {
            if let Some(host) = local_host {
                if head.host.as_deref() != Some(host) || !head.path.starts_with("/api/") || !self.local_enabled().unwrap_or(false) {
                    return Err(("403 Forbidden", "Use the paired Grimoire app on your phone."));
                }
            } else if head.path.starts_with("/api/") && !trusted_host(head.host.as_deref()) {
                return Err(("403 Forbidden", "Open Grimoire at your Mac's Tailscale address."));
            }
            let open = !head.path.starts_with("/api/") || head.path == "/api/pair" || health(head);
            if !open && self.phone_for(head.authorization.as_deref()).is_none() {
                if let Ok(mut refusal) = refusal.lock() {
                    *refusal = Some(self.refusal(head.authorization.as_deref()));
                }
                return Err(("401 Unauthorized", UNPAIRED));
            }
            if head.length.unwrap_or(0) > BODY_LIMIT {
                if open || !upload_route(head) {
                    return Err(("413 Payload Too Large", "The body is too large."));
                }
                if let Ok(mut deadline) = deadline.lock() {
                    *deadline = Instant::now() + UPLOAD_TIMEOUT;
                }
            }
            Ok(())
        };
        let read = {
            let read = http::read_request(&mut stream, UPLOAD_LIMIT, gate);
            tokio::pin!(read);
            loop {
                let until = deadline.lock().map_or_else(|_| Instant::now(), |d| *d);
                tokio::select! {
                    result = &mut read => break Some(result),
                    // The gate may have moved the deadline while this slept.
                    _ = tokio::time::sleep_until(until) => if deadline.lock().map_or(true, |d| Instant::now() >= *d) { break None },
                }
            }
        };
        let request = match read {
            Some(Ok(request)) => request,
            Some(Err(Some((status, text)))) => {
                let refusal = refusal.lock().ok().and_then(|mut r| r.take());
                let body = refusal.unwrap_or_else(|| error(text)).to_string();
                let _ = tokio::time::timeout(WRITE_TIMEOUT, http::reply_with(&mut stream, status, "application/json", &json_headers(), body.as_bytes())).await;
                return;
            }
            Some(Err(None)) | None => return,
        };
        if local_host.is_some() && !self.local_enabled().unwrap_or(false) {
            return;
        }
        let reply = self.route(request).await;
        if local_host.is_some() && !self.local_enabled().unwrap_or(false) {
            return;
        }
        let _ = tokio::time::timeout(WRITE_TIMEOUT, async {
            match reply {
                Reply::Json(status, value) => {
                    http::reply_with(&mut stream, status_line(status), "application/json", &json_headers(), value.to_string().as_bytes()).await
                }
                Reply::File(bytes, mime) => {
                    let page = mime.starts_with("text/html");
                    let mut headers = vec![("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "no-referrer")];
                    if page {
                        headers.extend([("Content-Security-Policy", CSP), ("X-Frame-Options", "DENY"), ("Cache-Control", "no-cache")]);
                    } else {
                        // Vite names assets by their content, so a file never changes under its name.
                        headers.push(("Cache-Control", "public, max-age=31536000, immutable"));
                    }
                    http::reply_with(&mut stream, "200 OK", &mime, &headers, &bytes).await
                }
            }
        })
        .await;
    }

    async fn route(self: &Arc<Self>, request: http::Request) -> Reply {
        let head = &request.head;
        if !head.path.starts_with("/api/") {
            return match (head.method.as_str(), asset_path(&head.path).and_then(|p| self.assets.get(&p))) {
                ("GET", Some((bytes, mime))) => Reply::File(bytes, mime),
                _ => Reply::Json(404, error("Not found.")),
            };
        }
        if health(head) {
            return Reply::Json(200, json!({}));
        }
        if head.path == "/api/pair" {
            if head.method != "POST" {
                return Reply::Json(404, error("Not found."));
            }
            // JSON makes a browser ask first before another site can post here.
            if !head.content_type.as_deref().is_some_and(|t| t.starts_with("application/json")) {
                return Reply::Json(400, error("Bad pairing request."));
            }
            let (status, value) = self.pair(&request.body, Instant::now());
            // Only closing an unused listener needs a refresh. Don't wait on the VPN CLI after pairing.
            if !self.pairing_live(Instant::now()) && !self.has_phones() {
                self.rebind().await;
            }
            return Reply::Json(status, value);
        }
        let Some(phone) = self.phone_for(head.authorization.as_deref()) else {
            return Reply::Json(401, self.refusal(head.authorization.as_deref()));
        };
        let name = self.mark_seen(&phone).unwrap_or_else(|| "your phone".into());
        let parts: Vec<&str> = head.path["/api/".len()..].split('/').collect();
        let result = match (head.method.as_str(), parts.as_slice()) {
            ("GET", ["hello"]) => Ok(json!({ "mac": self.mac, "device": name, "deviceId": phone, "version": env!("CARGO_PKG_VERSION"), "companionVersion": 4 })),
            ("POST", ["unpair"]) => self.remove(&phone).await.map(|_| json!({})),
            ("GET", ["push"]) => self.push_settings(&phone, None),
            ("POST", ["push"]) => self.push_settings(&phone, Some(&request.body)),
            ("GET", ["today"]) => self.today(&phone),
            ("GET", ["inbox"]) => self.inbox(),
            ("POST", ["inbox", "answer"]) => self.answer_item(&request.body),
            ("POST", ["inbox", "dismiss"]) => self.dismiss_item(&request.body),
            ("GET", ["drafts"]) => crate::drafts::list(&self.db).and_then(to_value),
            ("POST", ["drafts", id, "send"]) => self.send_draft(id, &request.body),
            ("POST", ["drafts", id, "discard"]) => self.known_id(id).and_then(|_| self.actions.close_draft(id, false, None)).and_then(to_value),
            ("GET", ["familiars"]) => self.familiars(&phone),
            ("POST", ["familiars"]) => self.summon(&phone, &request.body).await,
            ("GET" | "POST", ["familiars", id, "messages"]) if id.starts_with("peer:") || id.starts_with("peer%") => {
                // encodeURIComponent escapes colons. Parse both segments before constructing a peer URL.
                let id = id.replace("%3A", ":").replace("%3a", ":");
                self.linked_messages(&phone, &id, &request).await
            }
            ("GET", ["familiars", id, "messages"]) => self.messages(id, &head.query),
            ("POST", ["familiars", id, "messages"]) => self.send(id, &name, &request.body),
            ("POST", ["familiars", id, "call"]) => self.start_call(id),
            ("POST", ["familiars", id, "heard"]) => self.heard(id, &request.body),
            ("POST", ["familiars", id, "stop"]) => self.stop(id, &request.body).await,
            ("GET", ["familiars", id, "models"]) => self.models(id).await,
            ("POST", ["familiars", id, "model"]) => self.set_model(id, &request.body).await,
            ("GET", ["events"]) => {
                let batch = self.events(&phone, &head.query).await;
                // The phone may have been removed while it waited.
                if !self.tokens.lock().is_ok_and(|t| t.contains_key(&phone)) {
                    return Reply::Json(401, self.refusal(head.authorization.as_deref()));
                }
                Ok(batch)
            }
            _ => return Reply::Json(404, error("Not found.")),
        };
        match result {
            Ok(value) => Reply::Json(200, value),
            Err(e) => Reply::Json(400, error(&e)),
        }
    }

    // ----- What a phone can do -----

    fn known_id(&self, id: &str) -> Result<(), String> {
        link::valid_id(id).then_some(()).ok_or_else(|| "That item no longer exists.".into())
    }

    /// A familiar that lives on this Mac. A linked Mac's `peer:` id, an unknown id, or anything
    /// malformed is refused.
    fn familiar_here(&self, id: &str) -> Result<(), String> {
        match link::valid_id(id) && self.db.get_agent(id)?.is_some() {
            true => Ok(()),
            false => Err("That familiar isn't on this Mac.".into()),
        }
    }

    fn inbox(&self) -> Result<Value, String> {
        let mut items: Vec<_> = self.actions.approvals().iter().map(crate::inbox::approval_item).map(phone_item).collect();
        items.extend(crate::inbox::open_questions(&self.db)?);
        to_value(items)
    }

    /// Answers an item. Approval ids come from the CLIs and may hold any character, so ids travel in
    /// the body, and `kind` says which list to look in, so a question can't reach an approval.
    fn answer_item(&self, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Answer {
            id: String,
            kind: String,
            answer: String,
        }
        let Answer { id, kind, answer } = serde_json::from_slice(body).map_err(|_| "Bad answer.")?;
        if kind == "question" {
            self.actions.answer_question(&id, &answer)?;
            return Ok(json!({}));
        }
        if !self.actions.approvals().iter().any(|r| r.id == id && r.kind == kind) {
            return Err("That request has already been answered or timed out.".into());
        }
        let decision = match answer.as_str() {
            "once" => Decision::Once,
            "deny" => Decision::Deny,
            "always" => return Err("Always allow is only on your Mac. Allow it once from here.".into()),
            _ => return Err("Answer with once or deny.".into()),
        };
        self.actions.answer_approval(&id, decision)?;
        Ok(json!({}))
    }

    fn dismiss_item(&self, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Dismiss {
            id: String,
        }
        let Dismiss { id } = serde_json::from_slice(body).map_err(|_| "Bad request.")?;
        self.actions.dismiss_question(&id).map(|_| json!({}))
    }

    fn send_draft(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Send {
            to: Vec<String>,
            #[serde(default)]
            subject: Option<String>,
            body: String,
        }
        self.known_id(id)?;
        let send = serde_json::from_slice::<Send>(body).map_err(|_| "Bad draft.")?;
        let edits = Edits { to: send.to, subject: send.subject, body: send.body };
        to_value(self.actions.close_draft(id, true, Some(edits))?)
    }

    async fn linked_messages(&self, phone: &str, id: &str, request: &http::Request) -> Result<Value, String> {
        const DENIED: &str = "This familiar isn't available to this phone. Check linked chat in Phone settings on your Mac.";
        if link::parse_remote(id).is_none() || !self.linked_chat(phone) {
            return Err(DENIED.into());
        }
        let known = link::remote_familiars().into_iter().find(|agent| agent["id"] == id).ok_or(DENIED)?;
        if known["home"]["online"] != true {
            return Err("The linked Mac is offline. Open Grimoire and check Tailscale on that Mac.".into());
        }
        let reply = if request.head.method == "GET" {
            let number = |key| http::query_param(&request.head.query, key).and_then(|v| v.parse::<i64>().ok());
            let messages = link::messages(id, number("before"), Some(number("limit").unwrap_or(50).clamp(1, 200))).await?;
            if !self.linked_chat(phone) { return Err(DENIED.into()); }
            Value::Array(messages.iter().map(linked_message).collect())
        } else {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Text { text: String }
            let body = serde_json::from_slice::<Text>(&request.body).map_err(|_| "Only text can be sent to a linked Mac.")?;
            let text = body.text.trim();
            if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
                return Err(format!("Send between 1 and {MAX_TEXT_CHARS} characters."));
            }
            if !self.linked_chat(phone) { return Err(DENIED.into()); }
            let sent = link::send(id, text).await?;
            if !self.linked_chat(phone) {
                return Err("Sent. Linked chat was turned off, so this phone can no longer see the reply.".into());
            }
            linked_message(&sent)
        };
        Ok(reply)
    }

    fn paired_phone(&self, id: &str) -> Result<Phone, String> {
        self.phones()?.into_iter().find(|p| p.id == id).ok_or_else(|| "This phone is no longer paired.".into())
    }

    async fn summon(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        use crate::db::{Access, Avatar, Provider};
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Summon {
            name: String,
            provider: Provider,
            peer_id: Option<String>,
        }
        let request: Summon = serde_json::from_slice(body).map_err(|_| "Check the name and provider.")?;
        let phone = self.paired_phone(id)?;
        if !phone.summon {
            return Err("Enable Summon in Phone settings on your Mac.".into());
        }
        if let Some(peer) = &request.peer_id {
            if !phone.linked_chat || !link::valid_id(peer) {
                return Err("Enable Linked chat for this phone on your Mac.".into());
            }
        }
        if !request.provider.codex_or_claude() {
            return Err("Choose Claude or Codex.".into());
        }
        let name = crate::clean_name(&request.name)?;
        let input = link::NewFamiliar {
            avatar: Avatar::for_seed(&name), name, provider: request.provider,
            model: None, effort: None, workspace: None, access: Access::Workspace, tools: None,
        };
        let linked = request.peer_id.is_some();
        let made = self.actions.summon(input, request.peer_id).await?;
        if linked && !self.linked_chat(id) {
            return Err("Created the familiar. Linked chat was turned off, so check the list on your Mac.".into());
        }
        Ok(made)
    }

    fn familiars(&self, id: &str) -> Result<Value, String> {
        let phone = self.paired_phone(id)?;
        let recent: HashMap<_, _> = self.db.last_messages()?.into_iter().map(|m| {
            let preview = json!({
                "role": m.role, "text": m.text.chars().take(140).collect::<String>(),
                "status": m.status, "createdAt": m.created_at
            });
            (m.agent_id, preview)
        }).collect();
        let mut familiars: Vec<Value> = Vec::new();
        for agent in self.db.list_agents()? {
            let mut item = familiar_value(&agent);
            item["chatId"] = match crate::chats::current(&self.db, &agent.id)? {
                Some(chat_id) => Value::String(chat_id),
                None => Value::Null,
            };
            if let Some(preview) = recent.get(&agent.id) {
                item["recent"] = preview.clone();
            }
            familiars.push(item);
        }
        let mut here: Vec<String> = self.actions.busy().into_iter().filter(|id| !link::is_remote(id)).collect();
        if phone.linked_chat {
            let busy = link::remote_busy();
            for agent in link::remote_familiars() {
                if let Some(item) = linked_familiar(&agent) {
                    if busy.iter().any(|id| item["id"] == *id) { here.push(item["id"].as_str().unwrap_or_default().into()); }
                    familiars.push(item);
                }
            }
        }
        let mut targets = Vec::new();
        if phone.summon {
            targets.push(json!({"name": self.mac}));
            if phone.linked_chat {
                if let Ok(status) = link::link_status() {
                    for peer in status.peers {
                        targets.push(json!({"name": peer.name, "peerId": peer.id, "online": peer.online}));
                    }
                }
            }
        }
        Ok(json!({ "familiars": familiars, "busy": here, "summon": targets, "installId": link::current().map(|l| l.install_id().to_owned()) }))
    }

    fn messages(&self, id: &str, query: &str) -> Result<Value, String> {
        self.familiar_here(id)?;
        let number = |key| http::query_param(query, key).and_then(|v| v.parse::<i64>().ok());
        let mut messages = self.db.list_messages(id, number("before"), number("limit").unwrap_or(50).clamp(1, 200))?;
        crate::attachments::attach(&self.db, &mut messages)?;
        messages.iter().map(|m| to_value(m).map(phone_message)).collect::<Result<_, _>>().map(Value::Array)
    }

    fn send(&self, id: &str, phone: &str, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Send {
            text: String,
            #[serde(default)]
            attachment: Option<File>,
            /// Said on a voice call, so it stays out of the chat.
            #[serde(default)]
            call: bool,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            name: String,
            data: String,
        }
        self.familiar_here(id)?;
        let send = serde_json::from_slice::<Send>(body).map_err(|_| "Bad message.")?;
        let text = send.text.trim().to_string();
        if text.is_empty() && send.attachment.is_none() {
            return Err("The message is empty.".into());
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(format!("Keep a message under {MAX_TEXT_CHARS} characters."));
        }
        if send.call {
            return self.actions.send_call(id, text, &format!("From {phone}")).and_then(to_value).map(phone_message);
        }
        let Some(file) = send.attachment else {
            return self.actions.send(id, text, &format!("From {phone}")).and_then(to_value).map(phone_message);
        };
        let bytes = decode_file(&file.data)?;
        let staged = crate::attachments::stage(&self.attachments, &file.name, &bytes)?;
        // The runtime refuses familiars that can't take files, like local models or ones on another
        // Mac. Whatever it refuses, the staged file goes too.
        let sent = crate::attachments::Staged::new(self.attachments.clone(), vec![staged.token.clone()]).and_then(|files| self.actions.send_with(id, text, &format!("From {phone}"), files));
        if sent.is_err() {
            crate::attachments::unstage(&self.attachments, &staged.token);
        }
        sent.and_then(to_value).map(phone_message)
    }

    fn start_call(&self, id: &str) -> Result<Value, String> {
        self.familiar_here(id)?;
        self.actions.start_call(id);
        Ok(json!({}))
    }

    fn heard(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Heard {
            message_id: i64,
            heard: bool,
        }
        self.familiar_here(id)?;
        let Heard { message_id, heard } = serde_json::from_slice(body).map_err(|_| "Bad request.")?;
        self.actions.heard(id, message_id, heard);
        Ok(json!({}))
    }

    /// Stops a familiar's turn on this Mac. The body is `{}`.
    async fn stop(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stop {}
        self.familiar_here(id)?;
        serde_json::from_slice::<Stop>(body).map_err(|_| "Bad request.")?;
        self.actions.stop(id).await.map(|_| json!({}))
    }

    /// A familiar here whose model a phone may change. An ACP agent is set up in Familiar settings.
    fn model_familiar(&self, id: &str) -> Result<crate::db::Agent, String> {
        self.familiar_here(id)?;
        let agent = self.db.get_agent(id)?.ok_or("That familiar isn't on this Mac.")?;
        if agent.provider == crate::db::Provider::Acp {
            return Err("Change an ACP agent in Familiar settings on your Mac.".into());
        }
        Ok(agent)
    }

    /// The models the familiar's provider lists, and the one it saved. No saved model means the provider's default.
    async fn models(&self, id: &str) -> Result<Value, String> {
        let agent = self.model_familiar(id)?;
        let models: Vec<Value> = self.actions.models(&agent.provider).await?.into_iter()
            .map(|m| json!({ "id": m.id, "name": m.name, "description": m.description, "isDefault": m.is_default }))
            .collect();
        Ok(json!({ "selected": agent.model, "active": agent.active_model, "models": models }))
    }

    /// Saves a model the provider lists. The effort stays only if the new model offers it, as on the Mac.
    async fn set_model(&self, id: &str, body: &[u8]) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Pick {
            model: String,
        }
        let agent = self.model_familiar(id)?;
        let Pick { model } = serde_json::from_slice(body).map_err(|_| "Bad request.")?;
        let models = self.actions.models(&agent.provider).await?;
        let next = models.iter().find(|m| m.id == model).ok_or("That model isn't offered any more. Pick another.")?;
        let effort = agent.effort.filter(|e| next.efforts.contains(e));
        self.actions.set_model(id, model, effort).await.map(|saved| familiar_value(&saved))
    }
}

enum Reply {
    Json(u16, Value),
    File(Vec<u8>, String),
}

fn json_headers() -> [(&'static str, &'static str); 3] {
    [("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "no-referrer")]
}

fn to_value(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

// ---------- The app's side ----------

/// The runtime and approval gate, shared by the phone companion and Telegram.
pub(crate) struct AppActions {
    pub(crate) app: tauri::AppHandle,
    pub(crate) db: Arc<Db>,
    pub(crate) runtime: Arc<crate::runtime::Runtime>,
    pub(crate) approvals: Arc<crate::approvals::Approvals>,
    /// The window event that tells the channel's settings page to reload.
    pub(crate) changed: &'static str,
}

impl Actions for AppActions {
    fn summon(&self, input: link::NewFamiliar, peer: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            if let Some(peer) = peer {
                let made = link::create(&peer, input).await.map_err(|_| "Check the familiar list and the linked Mac before trying again.")?;
                return linked_familiar(&made).ok_or_else(|| "Check the familiar list on the linked Mac.".into());
            }
            let made = crate::new_agent(&self.db, input.into()).await.map_err(|_| "Couldn't create the familiar. Check Grimoire on your Mac.")?;
            let _ = tauri::Emitter::emit(&self.app, "agents_changed", ());
            Ok(familiar_value(&made.agent))
        })
    }

    fn busy(&self) -> Vec<String> {
        self.runtime.busy_agents()
    }

    fn send(&self, agent_id: &str, text: String, source: &str) -> Result<Message, String> {
        self.runtime.send(agent_id, text, Some(source))
    }

    fn send_with(&self, agent_id: &str, text: String, source: &str, staged: crate::attachments::Staged) -> Result<Message, String> {
        self.runtime.send_with(agent_id, text, Some(source), staged)
    }

    fn start_call(&self, agent_id: &str) {
        self.runtime.start_call(agent_id);
    }

    fn send_call(&self, agent_id: &str, text: String, source: &str) -> Result<Message, String> {
        self.runtime.send_call(agent_id, text, Some(source))
    }

    fn heard(&self, agent_id: &str, message_id: i64, heard: bool) {
        self.runtime.heard(agent_id, message_id, heard);
    }

    fn stop(&self, agent_id: &str) -> BoxFuture<'_, Result<(), String>> {
        let agent_id = agent_id.to_string();
        Box::pin(async move { self.runtime.stop(&agent_id).await })
    }

    fn models(&self, provider: &crate::db::Provider) -> BoxFuture<'_, Result<Vec<crate::providers::ModelOption>, String>> {
        let provider = provider.clone();
        Box::pin(async move { self.runtime.list_models(&provider).await })
    }

    fn set_model(&self, agent_id: &str, model: String, effort: Option<String>) -> BoxFuture<'_, Result<crate::db::Agent, String>> {
        let agent_id = agent_id.to_string();
        Box::pin(async move {
            let agent = self.db.get_agent(&agent_id)?.ok_or("That familiar no longer exists.")?;
            let changes = crate::AgentChanges {
                name: agent.name, provider: None, model: Some(model), access: agent.access,
                avatar: agent.avatar, effort, coven_id: None,
            };
            crate::save_agent(&self.app, &self.db, &self.runtime, &agent_id, changes, None).await
        })
    }

    fn approvals(&self) -> Vec<Request> {
        self.approvals.waiting()
    }

    fn answer_approval(&self, id: &str, decision: Decision) -> Result<(), String> {
        self.approvals.answer(id, decision)
    }

    fn answer_question(&self, id: &str, answer: &str) -> Result<(), String> {
        crate::inbox::answer(&self.app, &self.db, &self.runtime, id, answer)
    }

    fn dismiss_question(&self, id: &str) -> Result<(), String> {
        crate::inbox::close_unanswered(&self.app, &self.db, id)
    }

    fn close_draft(&self, id: &str, sent: bool, edits: Option<Edits>) -> Result<Draft, String> {
        crate::drafts::finish(&self.app, &self.db, &self.runtime, id, sent, edits)
    }

    fn changed(&self) {
        let _ = tauri::Emitter::emit(&self.app, self.changed, ());
    }
}

/// Tailscale, as the link already checks it.
struct LinkNetwork;

impl Network for LinkNetwork {
    fn addresses(&self) -> BoxFuture<'_, Option<Vec<IpAddr>>> {
        Box::pin(async {
            match link::current() {
                Some(link) => link.check_tailnet().await,
                None => None,
            }
        })
    }

    fn trusts(&self, ip: IpAddr) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            match link::current() {
                Some(link) => link.trusts(ip).await,
                None => false,
            }
        })
    }
}

struct AppAssets(tauri::AppHandle);

impl Assets for AppAssets {
    fn get(&self, path: &str) -> Option<(Vec<u8>, String)> {
        self.0.asset_resolver().get(path.to_string()).map(|asset| (asset.bytes, asset.mime_type))
    }
}

static COMPANION: std::sync::OnceLock<Arc<Companion>> = std::sync::OnceLock::new();

fn running() -> Result<&'static Arc<Companion>, String> {
    COMPANION.get().ok_or_else(|| "The phone companion isn't running.".into())
}

/// The window events a phone follows, under the names the phone knows them by.
const RELAYED: [(&str, &str); 11] = [
    ("link_reload", "linked"),
    ("daily_changed", "today"),
    ("message", "message"),
    ("delta", "delta"),
    ("agent_status", "status"),
    ("inbox_changed", "inbox"),
    ("approval_requested", "inbox"),
    ("approval_closed", "inbox"),
    ("drafts_changed", "drafts"),
    ("agents_changed", "familiars"),
    ("chats_changed", "chat"),
];

/// Keep only chat fields from a linked Mac. The event batch applies each phone's current grant.
fn linked_event(kind: &str, payload: &str) -> Option<(&'static str, Value)> {
    let value: Value = serde_json::from_str(payload).ok()?;
    if (kind == "familiars" || kind == "linked") && value["peerId"].is_string() {
        return Some(("linked", Value::Null));
    }
    let id = value["agentId"].as_str()?;
    link::parse_remote(id)?;
    match kind {
        "message" => Some(("message", linked_message(&value))),
        "delta" => Some(("delta", json!({"agentId": id, "messageId": value["messageId"], "chunk": value["chunk"]}))),
        "status" => Some(("status", json!({"agentId": id, "busy": value["busy"] == true}))),
        "linked" => Some(("chat", json!({"agentId": id}))),
        _ => None,
    }
}

/// What a local window event becomes for a phone.
fn relayed(kind: &str, payload: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
    match kind {
        "message" | "delta" | "status" => {
            if value["agentId"].as_str().is_none_or(link::is_remote) {
                return None;
            }
            Some(phone_message(value))
        }
        // Relayed changes from linked Macs carry a payload; this Mac's own have none.
        "familiars" if !value.is_null() => None,
        // The familiar's current chat changed, so a phone showing it reloads.
        "chat" => match value["agentId"].as_str() {
            Some(agent) if value["switched"] == json!(true) && !link::is_remote(agent) => Some(json!({ "agentId": agent })),
            _ => None,
        },
        _ => Some(Value::Null),
    }
}

/// Starts the companion: follows the window events phones care about and opens the port once a
/// phone is paired or a pairing code is live.
pub fn install(
    app: &tauri::AppHandle,
    db: Arc<Db>,
    secrets: Arc<dyn SecretStore>,
    runtime: Arc<crate::runtime::Runtime>,
    approvals: Arc<crate::approvals::Approvals>,
    mac: String,
) -> Result<(), String> {
    use tauri::Listener;
    let actions = Arc::new(AppActions { app: app.clone(), db: db.clone(), runtime, approvals, changed: CHANGED });
    let attachments = crate::attachments::app_root(app)?;
    let companion = Companion::new(db, secrets, actions, Arc::new(LinkNetwork), Arc::new(AppAssets(app.clone())), mac, PORT, attachments)?;
    if COMPANION.set(companion.clone()).is_err() {
        return Ok(());
    }
    for (event, kind) in RELAYED {
        let companion = companion.clone();
        app.listen_any(event, move |e| {
            if let Some((kind, payload)) = linked_event(kind, e.payload()) {
                companion.record(kind, payload);
            } else if kind != "linked" {
                if let Some(payload) = relayed(kind, e.payload()) { companion.record(kind, payload); }
            }
        });
    }
    tauri::async_runtime::spawn(companion.listen());
    Ok(())
}

#[tauri::command]
pub fn companion_status() -> Result<CompanionStatus, String> {
    running()?.status()
}

#[tauri::command]
pub async fn companion_start_pairing(local: bool) -> Result<PairingCode, String> {
    let companion = running()?;
    companion.db.set_setting(LOCAL, if local { "on" } else { "off" })?;
    companion.start_pairing().await
}

#[tauri::command]
pub async fn companion_set_local(enabled: bool) -> Result<(), String> {
    running()?.set_local(enabled).await
}

#[tauri::command]
pub fn companion_set_mcp(enabled: bool) -> Result<(), String> {
    running()?.set_mcp(enabled)
}

#[tauri::command]
pub fn companion_share_brief(phone_id: String, enabled: bool) -> Result<(), String> {
    running()?.share_brief(&phone_id, enabled)
}

#[tauri::command]
pub fn companion_linked_chat(phone_id: String, enabled: bool) -> Result<(), String> {
    running()?.update_phone(&phone_id, "familiars", |phone| phone.linked_chat = enabled)
}

#[tauri::command]
pub fn companion_summon(phone_id: String, enabled: bool) -> Result<(), String> {
    running()?.update_phone(&phone_id, "familiars", |phone| phone.summon = enabled)
}

#[tauri::command]
pub async fn companion_remove(phone_id: String) -> Result<(), String> {
    running()?.remove(&phone_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::{Attachment, Kind, Staged};
    use crate::db::{Access, Agent, Avatar, Provider};
    use crate::drafts::DraftState;
    use crate::vault::MemoryStore;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Default)]
    struct FakeActions {
        sent: Mutex<Vec<(String, String, String)>>,
        approvals: Mutex<Vec<Request>>,
        decided: Mutex<Vec<(String, Decision)>>,
        answered: Mutex<Vec<(String, String)>>,
        closed: Mutex<Vec<(String, bool, Option<Edits>)>>,
        with_files: Mutex<Vec<(String, String)>>,
        stopped: Mutex<Vec<String>>,
        said: Mutex<Vec<(String, String, String)>>,
        started_call: Mutex<Vec<String>>,
        heard: Mutex<Vec<(String, i64, bool)>>,
        picked: Mutex<Vec<(String, String, Option<String>)>>,
    }

    impl Actions for FakeActions {
        fn summon(&self, input: link::NewFamiliar, peer: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
            assert_eq!(input.access, Access::Workspace);
            assert!(input.workspace.is_none() && input.model.is_none() && input.tools.is_none());
            Box::pin(async move { Ok(json!({"name": input.name, "peer": peer})) })
        }

        fn busy(&self) -> Vec<String> {
            vec!["ada".into(), "peer:mac:remote".into()]
        }
        fn send(&self, agent_id: &str, text: String, source: &str) -> Result<Message, String> {
            self.sent.lock().unwrap().push((agent_id.into(), text.clone(), source.into()));
            Ok(Message { id: 1, agent_id: agent_id.into(), role: "user".into(), text, status: "done".into(), source: Some(source.into()), created_at: 0, updated_at: None, attachments: Vec::new() })
        }
        fn start_call(&self, agent_id: &str) {
            self.started_call.lock().unwrap().push(agent_id.into());
        }
        fn send_call(&self, agent_id: &str, text: String, source: &str) -> Result<Message, String> {
            self.said.lock().unwrap().push((agent_id.into(), text.clone(), source.into()));
            Ok(Message { id: 3, agent_id: agent_id.into(), role: crate::calls::HEARD.into(), text, status: "done".into(), source: Some(source.into()), created_at: 0, updated_at: None, attachments: Vec::new() })
        }
        fn heard(&self, agent_id: &str, message_id: i64, heard: bool) {
            self.heard.lock().unwrap().push((agent_id.into(), message_id, heard));
        }
        /// Refuses "lm" the way the runtime refuses a local model. Leaves the staged file in place.
        fn send_with(&self, agent_id: &str, text: String, source: &str, staged: Staged) -> Result<Message, String> {
            if agent_id == "lm" || staged.is_empty() {
                return Err("Local models accept text only. Remove the attachments and try again.".into());
            }
            self.with_files.lock().unwrap().push((agent_id.into(), text.clone()));
            let attachment = Attachment { id: 1, message_id: 2, name: "notes.txt".into(), kind: Kind::File, size: 5, path: "/Users/me/secret/notes.txt".into() };
            Ok(Message { id: 2, agent_id: agent_id.into(), role: "user".into(), text, status: "done".into(), source: Some(source.into()), created_at: 0, updated_at: None, attachments: vec![attachment] })
        }
        fn stop(&self, agent_id: &str) -> BoxFuture<'_, Result<(), String>> {
            self.stopped.lock().unwrap().push(agent_id.into());
            Box::pin(async { Ok(()) })
        }
        fn models(&self, _provider: &Provider) -> BoxFuture<'_, Result<Vec<crate::providers::ModelOption>, String>> {
            let model = |id: &str, efforts: &[&str]| crate::providers::ModelOption {
                id: id.into(), name: id.into(), description: String::new(),
                efforts: efforts.iter().map(|e| e.to_string()).collect(), default_effort: None, is_default: false,
            };
            Box::pin(async move { Ok(vec![model("claude-opus-5-5", &["low", "high"]), model("claude-haiku-5-5", &[])]) })
        }
        fn set_model(&self, agent_id: &str, model: String, effort: Option<String>) -> BoxFuture<'_, Result<Agent, String>> {
            self.picked.lock().unwrap().push((agent_id.into(), model.clone(), effort.clone()));
            let saved = Agent { model: Some(model), effort, active_model: Some("claude-sonnet-5-5".into()), ..agent(agent_id) };
            Box::pin(async move { Ok(saved) })
        }
        fn approvals(&self) -> Vec<Request> {
            self.approvals.lock().unwrap().clone()
        }
        fn answer_approval(&self, id: &str, decision: Decision) -> Result<(), String> {
            self.decided.lock().unwrap().push((id.into(), decision));
            Ok(())
        }
        fn answer_question(&self, id: &str, answer: &str) -> Result<(), String> {
            self.answered.lock().unwrap().push((id.into(), answer.into()));
            Ok(())
        }
        fn dismiss_question(&self, _id: &str) -> Result<(), String> {
            Ok(())
        }
        fn close_draft(&self, id: &str, sent: bool, edits: Option<Edits>) -> Result<Draft, String> {
            self.closed.lock().unwrap().push((id.into(), sent, edits));
            Ok(Draft {
                id: id.into(),
                agent_id: "ada".into(),
                channel: crate::drafts::Channel::Email,
                to: vec![],
                subject: None,
                body: String::new(),
                note: None,
                state: if sent { DraftState::Sent } else { DraftState::Discarded },
                created_at: 0,
                closed_at: Some(0),
            })
        }
        fn changed(&self) {}
    }

    /// Loopback stands in for the tailnet.
    struct Loopback;

    impl Network for Loopback {
        fn addresses(&self) -> BoxFuture<'_, Option<Vec<IpAddr>>> {
            Box::pin(async { Some(vec![IpAddr::from([127, 0, 0, 1])]) })
        }
        fn trusts(&self, ip: IpAddr) -> BoxFuture<'_, bool> {
            Box::pin(async move { ip.is_loopback() })
        }
    }

    /// A Mac with no tailnet.
    pub(super) struct Offline;

    impl Network for Offline {
        fn addresses(&self) -> BoxFuture<'_, Option<Vec<IpAddr>>> {
            Box::pin(async { None })
        }
        fn trusts(&self, _ip: IpAddr) -> BoxFuture<'_, bool> {
            Box::pin(async { false })
        }
    }

    struct Page;

    impl Assets for Page {
        fn get(&self, path: &str) -> Option<(Vec<u8>, String)> {
            match path {
                "phone.html" => Some((b"<!doctype html>phone".to_vec(), "text/html".into())),
                "assets/app-1.js" => Some((b"js".to_vec(), "text/javascript".into())),
                _ => None,
            }
        }
    }

    pub(super) struct Setup {
        pub(super) companion: Arc<Companion>,
        actions: Arc<FakeActions>,
        secrets: Arc<MemoryStore>,
        db: Arc<Db>,
        attachments: PathBuf,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.attachments);
        }
    }

    pub(super) fn setup() -> Setup {
        setup_with(Arc::new(Loopback))
    }

    pub(super) fn setup_with(network: Arc<dyn Network>) -> Setup {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let secrets = Arc::new(MemoryStore::new());
        let actions = Arc::new(FakeActions::default());
        let attachments = std::env::temp_dir().join(format!("grimoire-companion-{}", uuid::Uuid::new_v4()));
        let companion =
            Companion::new(db.clone(), secrets.clone(), actions.clone(), network, Arc::new(Page), "Studio".into(), 0, attachments.clone()).unwrap();
        Setup { companion, actions, secrets, db, attachments }
    }

    /// The files waiting in staging, by name and bytes.
    fn staged_files(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
        let Ok(dirs) = std::fs::read_dir(root.join("staging")) else { return Vec::new() };
        dirs.flatten()
            .flat_map(|dir| std::fs::read_dir(dir.path()).unwrap().flatten())
            .map(|file| (file.file_name().to_string_lossy().into_owned(), std::fs::read(file.path()).unwrap()))
            .collect()
    }

    fn familiar(db: &Db, id: &str) {
        db.insert_agent(&agent(id)).unwrap();
    }

    fn agent(id: &str) -> Agent {
        Agent {
            id: id.into(),
            name: id.into(),
            provider: Provider::Claude,
            model: None,
            workspace: format!("/tmp/{id}"),
            access: Access::Workspace,
            session_id: Some("secret-session".into()),
            avatar: Avatar::for_seed(id),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        }
    }

    async fn start(companion: &Arc<Companion>) -> String {
        companion.start_pairing().await.unwrap();
        companion.status().unwrap().urls[0].trim_start_matches("http://").to_string()
    }

    /// Sends one request and returns the status code and body.
    pub(super) async fn call(address: &str, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> (u16, String) {
        call_as(address, "127.0.0.1", method, path, token, body).await
    }

    async fn call_as(address: &str, host: &str, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> (u16, String) {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let json = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n{auth}{json}Content-Length: {}\r\n\r\n{body}", body.len());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let status = response[9..12].parse().unwrap();
        let body = response.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
        (status, body)
    }

    pub(super) async fn setup_push() -> (Arc<Companion>, String) {
        let s = setup();
        paired(&s).await;
        let phone = s.companion.phones().unwrap()[0].id.clone();
        (s.companion.clone(), phone)
    }

    async fn paired(s: &Setup) -> (String, String) {
        let address = start(&s.companion).await;
        let code = s.companion.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        let (status, body) = call(&address, "POST", "/api/pair", None, Some(json!({ "code": code.to_lowercase(), "name": "Pocket" }))).await;
        assert_eq!(status, 200, "{body}");
        let reply: Value = serde_json::from_str(&body).unwrap();
        (address, reply["token"].as_str().unwrap().to_string())
    }

    #[tokio::test]
    async fn brief_sharing_requires_per_phone_consent_on_the_mac() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let (_, other) = paired(&s).await;
        let id = s.companion.phones().unwrap()[0].id.clone();
        assert_eq!(call(&address, "GET", "/api/today", None, None).await.0, 401);
        assert_eq!(call(&address, "POST", "/api/today", Some(&token), Some(json!({"shared":true}))).await.0, 404);
        for enabled in [false, true, false] {
            if enabled || s.companion.phones().unwrap()[0].share_brief {
                s.companion.share_brief(&id, enabled).unwrap();
            }
            for (bearer, allowed) in [(&token, enabled), (&other, false)] {
                let (code, body) = call(&address, "GET", "/api/today", Some(bearer), None).await;
                assert_eq!(code, 200);
                assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"shared":allowed, "brief":null}));
            }
        }
    }

    #[tokio::test]
    async fn nearby_requests_need_the_exact_host_and_never_serve_the_web_app() {
        let s = setup();
        let host = "192.168.0.2:47621";
        let status = |path: &'static str, given: &'static str| {
            let companion = s.companion.clone();
            async move {
                let (mut client, server) = tokio::io::duplex(4096);
                let task = tokio::spawn(async move { companion.answer(server, Some(host)).await });
                client.write_all(format!("GET {path} HTTP/1.1\r\nHost: {given}\r\n\r\n").as_bytes()).await.unwrap();
                let mut answer = String::new();
                client.read_to_string(&mut answer).await.unwrap();
                task.await.unwrap();
                answer[9..12].parse::<u16>().unwrap()
            }
        };
        assert_eq!(status("/api/health", host).await, 403);
        s.db.set_setting(LOCAL, "on").unwrap();
        assert_eq!(status("/api/health", host).await, 200);
        assert_eq!(status("/api/health", "other.local").await, 403);
        assert_eq!(status("/api/health", "192.168.0.3:47621").await, 403);
        assert_eq!(status("/api/hello", host).await, 401);
        assert_eq!(status("/", host).await, 403);
        s.companion.set_local(false).await.unwrap();
        assert_eq!(status("/api/health", host).await, 403);
    }

    #[tokio::test]
    async fn linked_chat_is_off_per_phone_and_revocation_filters_a_waiting_batch() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let (_, other) = paired(&s).await;
        let id = s.companion.phones().unwrap()[0].id.clone();
        assert!(!s.companion.linked_chat(&id));
        assert_eq!(call(&address, "POST", "/api/linked", Some(&token), Some(json!({"enabled":true}))).await.0, 404);
        let item = linked_familiar(&json!({"id":"peer:abc:ada","workspace":"secret","sessionId":"private","name":"Ada",
            "home":{"name":"Studio","peerId":"abc","online":true}})).unwrap();
        assert_eq!(item["home"], json!({"name":"Studio","online":true}));
        assert!(item.get("workspace").is_none() && item.get("sessionId").is_none() && item["acceptsFiles"] == false);
        s.companion.update_phone(&id, "familiars", |p| p.linked_chat = true).unwrap();
        let seq = s.companion.events.head();
        let (kind, payload) = linked_event("message", r#"{"agentId":"peer:abc:ada","text":"private reply","secret":"hidden"}"#).unwrap();
        s.companion.record(kind, payload);
        let read = |token: String| {
            let address = address.clone();
            async move { call(&address, "GET", &format!("/api/events?after={seq}&wait=0"), Some(&token), None).await.1 }
        };
        let result = read(token.clone()).await;
        assert!(result.contains("private reply") && !result.contains("hidden"));
        assert!(!read(other).await.contains("peer:"));
        s.companion.update_phone(&id, "familiars", |p| p.linked_chat = false).unwrap();
        assert!(!read(token.clone()).await.contains("peer:"));
        assert_eq!(call(&address, "GET", "/api/familiars/peer%3Aabc%3Aada/messages", Some(&token), None).await.0, 400);
    }

    #[tokio::test]
    async fn nothing_listens_until_pairing_starts_and_the_port_closes_without_phones() {
        let s = setup();
        s.companion.rebind().await;
        assert!(!s.companion.status().unwrap().listening);
        let (_, token) = paired(&s).await;
        assert!(s.companion.status().unwrap().listening);
        let phone = s.companion.phone_for(Some(&format!("Bearer {token}"))).unwrap();
        // The code was used up when the phone paired, so removing the only phone closes the port.
        s.companion.remove(&phone).await.unwrap();
        assert!(!s.companion.status().unwrap().listening);
    }

    #[tokio::test]
    async fn a_code_pairs_one_phone_once_and_its_token_lives_in_the_secret_store() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let phones = s.companion.phones().unwrap();
        assert_eq!(phones.len(), 1);
        assert_eq!(phones[0].name, "Pocket");
        assert_eq!(s.secrets.get(&token_key(&phones[0].id)).unwrap().as_deref(), Some(token.as_str()));
        assert!(!s.db.setting(PHONES).unwrap().unwrap().contains(&token), "the token stays out of the database");

        let (status, body) = call(&address, "GET", "/api/hello", Some(&token), None).await;
        assert_eq!(status, 200);
        let hello = serde_json::from_str::<Value>(&body).unwrap();
        assert_eq!(hello["device"], "Pocket");
        assert_eq!(hello["deviceId"], phones[0].id);
        assert_eq!(hello["companionVersion"], 4);

        // The code is used up.
        let again = call(&address, "POST", "/api/pair", None, Some(json!({ "code": "ABCD2345", "name": "Other" }))).await;
        assert_eq!(again.0, 403);
    }

    #[tokio::test]
    async fn expired_codes_and_five_misses_end_a_code() {
        let s = setup();
        s.companion.start_pairing().await.unwrap();
        let code = s.companion.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        assert!(!s.companion.check_code(&code, Instant::now() + link::CODE_TTL));
        assert!(s.companion.pairing.lock().unwrap().is_none());

        s.companion.start_pairing().await.unwrap();
        let code = s.companion.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        for _ in 0..link::CODE_TRIES {
            assert!(!s.companion.check_code("WRONG234", Instant::now()));
        }
        assert!(!s.companion.check_code(&code, Instant::now()));
    }

    #[tokio::test]
    async fn pairing_is_rate_limited() {
        let s = setup();
        let now = Instant::now();
        for _ in 0..link::PAIR_PER_MINUTE {
            assert_ne!(s.companion.pair(b"{}", now).0, 429);
        }
        assert_eq!(s.companion.pair(b"{}", now).0, 429);
        assert_ne!(s.companion.pair(b"{}", now + Duration::from_secs(61)).0, 429);
    }

    #[tokio::test]
    async fn the_api_needs_a_token_but_the_page_does_not() {
        let s = setup();
        let (address, token) = paired(&s).await;
        assert_eq!(call(&address, "GET", "/api/inbox", None, None).await.0, 401);
        assert_eq!(call(&address, "GET", "/api/inbox", Some(&"x".repeat(64)), None).await.0, 401);
        assert_eq!(call(&address, "GET", "/api/inbox", Some(&token), None).await.0, 200);
        let (status, body) = call(&address, "GET", "/", None, None).await;
        assert_eq!((status, body.as_str()), (200, "<!doctype html>phone"));
        assert_eq!(call(&address, "GET", "/assets/app-1.js", None, None).await.0, 200);
        for path in ["/assets/../grimoire.db", "/assets/.env", "/index.html", "/assets/"] {
            assert_eq!(call(&address, "GET", path, None, None).await.0, 404, "{path}");
        }
    }

    #[tokio::test]
    async fn removing_a_phone_revokes_its_token_at_once() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let phone = s.companion.phones().unwrap()[0].id.clone();
        s.companion.start_pairing().await.unwrap(); // keeps the port open after the phone goes
        s.companion.remove(&phone).await.unwrap();
        let (status, body) = call(&address, "GET", "/api/hello", Some(&token), None).await;
        assert_eq!((status, serde_json::from_str::<Value>(&body).unwrap()["removed"].as_bool()), (401, Some(true)));
        assert!(!s.db.setting(REMOVED).unwrap().unwrap().contains(&token), "only the hash is kept");
        // A phone this Mac never removed hears a plain refusal, so it keeps its pairing.
        let (status, body) = call(&address, "GET", "/api/hello", Some(&"x".repeat(64)), None).await;
        assert_eq!((status, serde_json::from_str::<Value>(&body).unwrap()), (401, error(UNPAIRED)));
        assert!(s.secrets.get(&token_key(&phone)).unwrap().is_none());
        assert!(s.companion.phones().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_phone_can_unpair_itself() {
        let s = setup();
        let (address, token) = paired(&s).await;
        s.companion.start_pairing().await.unwrap();
        assert_eq!(call(&address, "POST", "/api/unpair", Some(&token), None).await.0, 200);
        assert_eq!(call(&address, "GET", "/api/hello", Some(&token), None).await.0, 401);
    }

    #[tokio::test]
    async fn a_phone_is_told_it_was_removed_even_if_its_token_never_loaded() {
        let s = setup();
        let (address, token) = paired(&s).await;
        s.companion.start_pairing().await.unwrap();
        s.companion.tokens.lock().unwrap().clear(); // as after a start that couldn't read the Keychain
        let hello = || call(&address, "GET", "/api/hello", Some(&token), None);
        assert!(!hello().await.1.contains("removed"), "it's still paired");
        s.companion.remove(&s.companion.phones().unwrap()[0].id).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&hello().await.1).unwrap()["removed"], true);
    }

    #[tokio::test]
    async fn summoning_needs_per_phone_consent_and_a_separate_grant_for_linked_macs() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let (_, other) = paired(&s).await;
        let id = s.companion.phones().unwrap()[0].id.clone();
        let valid = json!({"name":" Ada ", "provider":"claude"});
        let post = |body| call(&address, "POST", "/api/familiars", Some(&token), Some(body));
        assert_eq!(post(valid.clone()).await.0, 400);
        s.companion.update_phone(&id, "familiars", |p| p.summon = true).unwrap();
        let list = call(&address, "GET", "/api/familiars", Some(&token), None).await.1;
        assert_eq!(serde_json::from_str::<Value>(&list).unwrap()["summon"], json!([{"name":"Studio"}]));
        assert_eq!(call(&address, "POST", "/api/familiars", Some(&other), Some(valid.clone())).await.0, 400);
        for (field, value) in [("workspace","~/secret"), ("host","me@pi"), ("access","full"), ("provider","acp"), ("name","  ")] {
            let mut invalid = valid.clone();
            invalid[field] = json!(value);
            assert_eq!(post(invalid).await.0, 400);
        }
        let (status, body) = post(valid.clone()).await;
        assert_eq!(status, 200);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["name"], "Ada");
        let linked = json!({"name":"Oak","provider":"codex","peerId":"work"});
        assert_eq!(post(linked.clone()).await.0, 400);
        s.companion.update_phone(&id, "familiars", |p| p.linked_chat = true).unwrap();
        assert_eq!(post(linked.clone()).await.0, 200);
        let mut with_tools = linked.clone();
        with_tools["tools"] = json!({"macApps":{"calendar":true}});
        assert_eq!(post(with_tools).await.0, 400);
        s.companion.update_phone(&id, "familiars", |p| p.summon = false).unwrap();
        assert_eq!(post(linked).await.0, 400);
    }

    #[tokio::test]
    async fn chat_reaches_only_familiars_on_this_mac() {
        let s = setup();
        familiar(&s.db, "ada");
        let (address, token) = paired(&s).await;
        let send = |id: &'static str, body: Value| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", &format!("/api/familiars/{id}/messages"), Some(&token), Some(body)).await }
        };
        for id in ["nobody", "peer:mac:ada", "..", "ada%2F.."] {
            assert_eq!(send(id, json!({ "text": "hi" })).await.0, 400, "{id}");
        }
        // The phone can't name who the message is from or for beyond the path.
        assert_eq!(send("ada", json!({ "text": "hi", "agentId": "other" })).await.0, 400);
        assert_eq!(send("ada", json!({ "text": "   " })).await.0, 400);
        assert_eq!(send("ada", json!({ "text": " hello " })).await.0, 200);
        assert_eq!(*s.actions.sent.lock().unwrap(), vec![("ada".into(), "hello".into(), "From Pocket".into())]);

        s.db.insert_message("ada", "assistant", &"é".repeat(200), "done").unwrap();
        let (status, body) = call(&address, "GET", "/api/familiars", Some(&token), None).await;
        assert_eq!(status, 200);
        let list: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(list["familiars"][0]["id"], "ada");
        assert_eq!(list["familiars"][0]["recent"]["text"], "é".repeat(140));
        assert!(list["familiars"][0].get("workspace").is_none() && list["familiars"][0].get("sessionId").is_none());
        assert_eq!(list["busy"], json!(["ada"]));
        assert_eq!(call(&address, "GET", "/api/familiars/peer:mac:ada/messages", Some(&token), None).await.0, 400);
        assert_eq!(call(&address, "GET", "/api/familiars/ada/messages", Some(&token), None).await.0, 200);
    }

    #[tokio::test]
    async fn approvals_answer_once_or_deny_and_questions_send_only_their_id() {
        let s = setup();
        // Codex names its approvals after the CLI's request id, quotes and all.
        let approval = r#"codex-1-"0""#;
        s.actions.approvals.lock().unwrap().push(Request {
            id: approval.into(),
            agent_id: "ada".into(),
            kind: "command",
            title: "Ada wants to run a command".into(),
            detail: "ls".into(),
            can_remember: true,
            secret: None,
        });
        let (address, token) = paired(&s).await;
        let (_, body) = call(&address, "GET", "/api/inbox", Some(&token), None).await;
        let items: Value = serde_json::from_str(&body).unwrap();
        let values: Vec<&str> = items[0]["options"].as_array().unwrap().iter().map(|o| o["value"].as_str().unwrap()).collect();
        assert_eq!(values, ["once", "deny"]);

        let answer = |body: Value| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", "/api/inbox/answer", Some(&token), Some(body)).await.0 }
        };
        assert_eq!(answer(json!({ "id": approval, "kind": "command", "answer": "always" })).await, 400);
        assert_eq!(answer(json!({ "id": approval, "kind": "vault", "answer": "once" })).await, 400, "the kind has to match");
        assert_eq!(answer(json!({ "id": approval, "kind": "command", "answer": "once" })).await, 200);
        assert_eq!(*s.actions.decided.lock().unwrap(), vec![(approval.to_string(), Decision::Once)]);

        // A question answered "once" stays a question, even with an approval's id.
        assert_eq!(answer(json!({ "id": approval, "kind": "question", "answer": "once" })).await, 200);
        assert_eq!(answer(json!({ "id": "q-1", "kind": "question", "answer": "Ship it", "agentId": "other" })).await, 400);
        assert_eq!(answer(json!({ "id": "q-1", "kind": "question", "answer": "Ship it" })).await, 200);
        assert_eq!(*s.actions.answered.lock().unwrap(), vec![(approval.to_string(), "once".to_string()), ("q-1".to_string(), "Ship it".to_string())]);
        assert_eq!(s.actions.decided.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_api_refuses_foreign_hosts_and_pairing_needs_json() {
        let s = setup();
        let (address, token) = paired(&s).await;
        for host in ["evil.example.com", "evil.example.com:47621", "", "100.64.0.1.evil.com"] {
            assert_eq!(call_as(&address, host, "GET", "/api/hello", Some(&token), None).await.0, 403, "{host}");
        }
        for host in ["100.101.102.103:47621", "[fd7a:115c:a1e0::1]:47621", "studio.tail1234.ts.net:47621", "studio:47621"] {
            assert_eq!(call_as(&address, host, "GET", "/api/hello", Some(&token), None).await.0, 200, "{host}");
        }
        s.companion.start_pairing().await.unwrap();
        let mut stream = TcpStream::connect(&address).await.unwrap();
        let body = r#"{"code":"ABCD2345","name":"x"}"#;
        let request = format!("POST /api/pair HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        assert_eq!(s.companion.pairing.lock().unwrap().as_ref().unwrap().misses, 0, "a refused request doesn't spend a try");
    }

    #[tokio::test]
    async fn a_poll_waiting_when_its_phone_is_removed_gets_401() {
        let s = setup();
        let (address, token) = paired(&s).await;
        s.companion.start_pairing().await.unwrap();
        let (_, body) = call(&address, "GET", "/api/events", Some(&token), None).await;
        let seq = serde_json::from_str::<Value>(&body).unwrap()["seq"].as_u64().unwrap();
        let poll = tokio::spawn({
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "GET", &format!("/api/events?after={seq}&wait=1"), Some(&token), None).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let phone = s.companion.phones().unwrap()[0].id.clone();
        s.companion.remove(&phone).await.unwrap();
        let (status, body) = poll.await.unwrap();
        assert_eq!((status, serde_json::from_str::<Value>(&body).unwrap()["removed"].as_bool()), (401, Some(true)));
    }

    #[tokio::test]
    async fn the_port_closes_when_a_code_runs_out_of_tries() {
        let s = setup();
        let address = start(&s.companion).await;
        for _ in 0..link::CODE_TRIES {
            call(&address, "POST", "/api/pair", None, Some(json!({ "code": "WRONG234", "name": "x" }))).await;
        }
        assert!(!s.companion.status().unwrap().listening);
    }

    #[tokio::test(start_paused = true)]
    async fn the_port_closes_when_a_code_expires() {
        let s = setup();
        s.companion.start_pairing().await.unwrap();
        assert!(s.companion.status().unwrap().listening);
        tokio::time::sleep(link::CODE_TTL + Duration::from_secs(1)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(!s.companion.status().unwrap().listening);
    }

    #[tokio::test]
    async fn drafts_send_with_edits_or_discard() {
        let s = setup();
        let (address, token) = paired(&s).await;
        let body = json!({ "to": ["a@example.com"], "subject": "Hi", "body": "Edited" });
        assert_eq!(call(&address, "POST", "/api/drafts/d-1/send", Some(&token), Some(body)).await.0, 200);
        assert_eq!(call(&address, "POST", "/api/drafts/d-2/discard", Some(&token), None).await.0, 200);
        let extra = json!({ "to": [], "body": "x", "agentId": "other" });
        assert_eq!(call(&address, "POST", "/api/drafts/d-3/send", Some(&token), Some(extra)).await.0, 400);
        let closed = s.actions.closed.lock().unwrap();
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0].2, Some(Edits { to: vec!["a@example.com".into()], subject: Some("Hi".into()), body: "Edited".into() }));
        assert_eq!((closed[1].1, &closed[1].2), (false, &None));
    }

    #[tokio::test]
    async fn events_reach_a_long_poll_only_once_a_phone_is_paired() {
        let s = setup();
        s.companion.record("inbox", Value::Null);
        assert_eq!(s.companion.events.head(), 0);
        let (address, token) = paired(&s).await;
        let (_, body) = call(&address, "GET", "/api/events", Some(&token), None).await;
        let seq = serde_json::from_str::<Value>(&body).unwrap()["seq"].as_u64().unwrap();
        let poll = tokio::spawn({
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "GET", &format!("/api/events?after={seq}&wait=5"), Some(&token), None).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        s.companion.record("drafts", Value::Null);
        let (_, body) = poll.await.unwrap();
        let batch: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(batch["events"], json!([{ "kind": "drafts", "payload": null }]));
    }

    #[tokio::test]
    async fn a_phone_stops_only_a_familiar_on_this_mac() {
        let s = setup();
        familiar(&s.db, "ada");
        let (address, token) = paired(&s).await;
        let stop = |id: &'static str, body: Option<Value>| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", &format!("/api/familiars/{id}/stop"), Some(&token), body).await.0 }
        };
        for id in ["nobody", "peer:mac:ada", ".."] {
            assert_eq!(stop(id, Some(json!({}))).await, 400, "{id}");
        }
        assert_eq!(stop("ada", Some(json!({ "agentId": "other" }))).await, 400);
        assert_eq!(stop("ada", None).await, 400, "the body is {{}}");
        assert_eq!(call(&address, "POST", "/api/familiars/ada/stop", None, Some(json!({}))).await.0, 401);
        assert_eq!(call(&address, "GET", "/api/familiars/ada/stop", Some(&token), None).await.0, 404);
        assert_eq!(stop("ada", Some(json!({}))).await, 200);
        assert_eq!(*s.actions.stopped.lock().unwrap(), ["ada"]);
    }

    #[tokio::test]
    async fn a_message_can_carry_one_file_up_to_4_mb() {
        use base64::Engine;
        let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        let s = setup();
        familiar(&s.db, "ada");
        familiar(&s.db, "lm");
        let (address, token) = paired(&s).await;
        let send = |id: &'static str, body: Value| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", &format!("/api/familiars/{id}/messages"), Some(&token), Some(body)).await }
        };

        // A file with no text is a message. Its name can't climb out of staging.
        let (status, body) = send("ada", json!({ "text": " ", "attachment": { "name": "../../notes.txt", "data": b64(b"hello") } })).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(*s.actions.with_files.lock().unwrap(), [("ada".to_string(), String::new())]);
        assert_eq!(staged_files(&s.attachments), [("notes.txt".to_string(), b"hello".to_vec())]);
        let reply: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(reply["source"], "From Pocket");
        assert_eq!(reply["attachments"], json!([{ "name": "notes.txt", "kind": "file", "size": 5 }]));
        assert!(!body.contains("/Users/me"), "no path reaches the phone");
        std::fs::remove_dir_all(s.attachments.join("staging")).unwrap();

        // A refused send leaves nothing in staging.
        assert_eq!(send("lm", json!({ "text": "hi", "attachment": { "name": "a.txt", "data": b64(b"x") } })).await.0, 400);
        assert!(staged_files(&s.attachments).is_empty());

        let bad = [
            json!({ "text": "hi", "attachment": { "name": "a.png", "data": format!("data:image/png;base64,{}", b64(b"x")) } }),
            json!({ "text": "hi", "attachment": { "name": "a.txt", "data": "aGVsbG8" } }),
            json!({ "text": "hi", "attachment": { "name": "a.txt", "data": b64(b"x"), "path": "/etc/hosts" } }),
            json!({ "text": "hi", "attachment": { "data": b64(b"x") } }),
            json!({ "text": "hi", "attachments": [] }),
        ];
        for body in bad {
            assert_eq!(send("ada", body.clone()).await.0, 400, "{body}");
        }
        assert_eq!(send("peer:mac:ada", json!({ "text": "", "attachment": { "name": "a.txt", "data": b64(b"x") } })).await.0, 400);

        let limit = vec![7u8; MAX_ATTACHMENT_BYTES];
        assert_eq!(send("ada", json!({ "text": "big", "attachment": { "name": "big.bin", "data": b64(&limit) } })).await.0, 200, "exactly 4 MB is fine");
        std::fs::remove_dir_all(s.attachments.join("staging")).unwrap();
        let (status, body) = send("ada", json!({ "text": "big", "attachment": { "name": "big.bin", "data": b64(&[limit, vec![7]].concat()) } })).await;
        assert_eq!((status, body.contains("4 MB")), (400, true), "{body}");
        assert!(staged_files(&s.attachments).is_empty());
    }

    #[tokio::test]
    async fn a_phone_picks_a_model_the_provider_lists() {
        let s = setup();
        s.db.insert_agent(&Agent { effort: Some("high".into()), ..agent("ada") }).unwrap();
        s.db.insert_agent(&Agent { provider: Provider::Acp, ..agent("relay") }).unwrap();
        let (address, token) = paired(&s).await;
        let pick = |id: &'static str, body: Value| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", &format!("/api/familiars/{id}/model"), Some(&token), Some(body)).await }
        };

        let (status, body) = call(&address, "GET", "/api/familiars/ada/models", Some(&token), None).await;
        assert_eq!(status, 200, "{body}");
        let listed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(listed["selected"], Value::Null);
        assert_eq!(listed["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), ["claude-opus-5-5", "claude-haiku-5-5"]);
        assert_eq!(call(&address, "GET", "/api/familiars/ada/models", None, None).await.0, 401);
        assert_eq!(call(&address, "POST", "/api/familiars/ada/model", None, Some(json!({ "model": "claude-opus-5-5" }))).await.0, 401);

        // Opus offers high, so the effort stays. Haiku offers none, so it's cleared, as on the Mac.
        let (status, body) = pick("ada", json!({ "model": "claude-opus-5-5" })).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["model"], "claude-opus-5-5", "the new pick shows before its first turn");
        assert_eq!(pick("ada", json!({ "model": "claude-haiku-5-5" })).await.0, 200);
        assert_eq!(*s.actions.picked.lock().unwrap(), [
            ("ada".into(), "claude-opus-5-5".into(), Some("high".into())),
            ("ada".into(), "claude-haiku-5-5".into(), None),
        ]);

        let (status, body) = pick("ada", json!({ "model": "gpt-9" })).await;
        assert_eq!((status, body.contains("isn't offered")), (400, true), "{body}");
        assert_eq!(pick("ada", json!({ "model": "claude-opus-5-5", "access": "full" })).await.0, 400, "only the model can change");
        assert_eq!(pick("ada", json!({ "model": "" })).await.0, 400);
        assert_eq!(pick("peer:mac:ada", json!({ "model": "claude-opus-5-5" })).await.0, 400);
        assert_eq!(pick("peer%3Amac%3Aada", json!({ "model": "claude-opus-5-5" })).await.0, 400);
        assert_eq!(call(&address, "GET", "/api/familiars/peer:mac:ada/models", Some(&token), None).await.0, 400);
        assert_eq!(pick("nobody", json!({ "model": "claude-opus-5-5" })).await.0, 400);
        assert_eq!(call(&address, "GET", "/api/familiars/relay/models", Some(&token), None).await.0, 400);
        assert_eq!(pick("relay", json!({ "model": "claude-opus-5-5" })).await.0, 400);
        assert_eq!(s.actions.picked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_call_is_sent_apart_from_messages() {
        let s = setup();
        familiar(&s.db, "ada");
        let (address, token) = paired(&s).await;
        let post = |path: &'static str, body: Value| {
            let (address, token) = (address.clone(), token.clone());
            async move { call(&address, "POST", path, Some(&token), Some(body)).await }
        };
        let (status, body) = post("/api/familiars/ada/messages", json!({ "text": " what's next? ", "call": true })).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["role"], "heard");
        assert_eq!(*s.actions.said.lock().unwrap(), [("ada".into(), "what's next?".into(), "From Pocket".into())]);
        assert!(s.actions.sent.lock().unwrap().is_empty());

        assert_eq!(post("/api/familiars/ada/heard", json!({ "messageId": 3, "heard": false })).await.0, 200);
        assert_eq!(*s.actions.heard.lock().unwrap(), [("ada".into(), 3, false)]);
        assert_eq!(post("/api/familiars/ada/heard", json!({ "messageId": 3 })).await.0, 400);
        assert_eq!(post("/api/familiars/nobody/heard", json!({ "messageId": 3, "heard": true })).await.0, 400);

        assert_eq!(post("/api/familiars/ada/call", json!({})).await.0, 200);
        assert_eq!(*s.actions.started_call.lock().unwrap(), ["ada"]);
        assert_eq!(post("/api/familiars/nobody/call", json!({})).await.0, 400);
        assert_eq!(post("/api/familiars/peer:mac:ada/call", json!({})).await.0, 400);
    }

    #[tokio::test]
    async fn only_a_paired_phones_message_may_be_large() {
        let s = setup();
        familiar(&s.db, "ada");
        let (address, token) = paired(&s).await;
        // Refused from the head alone, so these send no body.
        let refused = |path: &'static str, token: Option<String>, length: usize| {
            let address = address.clone();
            async move {
                let mut stream = TcpStream::connect(&address).await.unwrap();
                let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
                let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Length: {length}\r\n\r\n");
                stream.write_all(head.as_bytes()).await.unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).await.unwrap();
                response[9..12].to_string()
            }
        };
        let token = Some(token);
        assert_eq!(refused("/api/familiars/ada/messages", None, BODY_LIMIT + 1).await, "401");
        assert_eq!(refused("/api/pair", None, BODY_LIMIT + 1).await, "413");
        assert_eq!(refused("/api/inbox/answer", token.clone(), BODY_LIMIT + 1).await, "413");
        assert_eq!(refused("/api/familiars/ada/stop", token.clone(), BODY_LIMIT + 1).await, "413");
        assert_eq!(refused("/api/familiars/ada/messages", token.clone(), UPLOAD_LIMIT + 1).await, "413");
        // Large enough to be read, then refused for its text.
        let big = json!({ "text": "x".repeat(BODY_LIMIT) });
        assert_eq!(call(&address, "POST", "/api/familiars/ada/messages", token.as_deref(), Some(big)).await.0, 400);
    }

    #[tokio::test]
    async fn history_shows_a_files_name_and_size_but_not_its_path() {
        let s = setup();
        familiar(&s.db, "ada");
        let message = s.db.insert_message("ada", "user", "look", "done").unwrap();
        let file = crate::attachments::stage(&s.attachments, "notes.txt", b"hello").unwrap();
        Staged::new(s.attachments.clone(), vec![file.token]).unwrap().store(&s.db, message.id).unwrap();
        let (address, token) = paired(&s).await;
        let (status, body) = call(&address, "GET", "/api/familiars/ada/messages", Some(&token), None).await;
        assert_eq!(status, 200);
        let messages: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(messages[0]["attachments"], json!([{ "name": "notes.txt", "kind": "file", "size": 5 }]));
        assert!(!body.contains(&*s.attachments.to_string_lossy()), "{body}");
    }

    #[test]
    fn linked_macs_familiars_and_attachment_paths_stay_off_the_phone() {
        assert_eq!(relayed("message", r#"{"agentId":"peer:m:a","text":"x"}"#), None);
        let message = r#"{"agentId":"ada","text":"x","attachments":[{"id":3,"messageId":1,"name":"a.png","kind":"image","size":9,"path":"/x/a.png"}]}"#;
        assert_eq!(relayed("message", message), Some(json!({ "agentId": "ada", "text": "x", "attachments": [{ "name": "a.png", "kind": "image", "size": 9 }] })));
        assert_eq!(relayed("message", r#"{"agentId":"ada","text":"x","attachments":"/x"}"#), Some(json!({ "agentId": "ada", "text": "x", "attachments": [] })));
        assert_eq!(relayed("familiars", r#"{"peerId":"m"}"#), None);
        assert_eq!(relayed("familiars", "null"), Some(Value::Null));
        assert_eq!(relayed("inbox", r#"{"id":"r"}"#), Some(Value::Null));
        assert_eq!(relayed("chat", r#"{"agentId":"ada","switched":true}"#), Some(json!({ "agentId": "ada" })));
        assert_eq!(relayed("chat", r#"{"agentId":"ada","switched":false}"#), None);
        assert_eq!(relayed("chat", r#"{"agentId":"peer:m:a","switched":true}"#), None);
    }

    #[tokio::test]
    async fn familiars_include_current_chat_id_and_reflect_switches() {
        let s = setup();
        familiar(&s.db, "ada");
        let (address, token) = paired(&s).await;

        let (status, body) = call(&address, "GET", "/api/familiars", Some(&token), None).await;
        assert_eq!(status, 200);
        let first: Value = serde_json::from_str(&body).unwrap();
        assert!(first["familiars"][0]["chatId"].is_null());

        s.db.insert_message("ada", "user", "hello", "done").unwrap();
        let (_, body) = call(&address, "GET", "/api/familiars", Some(&token), None).await;
        let second: Value = serde_json::from_str(&body).unwrap();
        let chat1 = second["familiars"][0]["chatId"].as_str().expect("chatId after first message").to_string();

        let next = crate::chats::start(&s.db, "ada").unwrap();
        let (_, body) = call(&address, "GET", "/api/familiars", Some(&token), None).await;
        let third: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(third["familiars"][0]["chatId"].as_str(), Some(next.id.as_str()));
        assert_ne!(chat1, next.id);
    }
}
