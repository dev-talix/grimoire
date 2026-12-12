//! Discord and WhatsApp messages, sent only after the person confirms each one.
//!
//! The person adds every destination themselves in Settings > Channels: a Discord webhook, or a
//! WhatsApp contact's number. A message waits until the person opens it, reads the exact text and
//! destination, and confirms. A familiar can only prepare one with `prepare_chat_message`. The
//! confirm call carries the destination and text the window showed, and Grimoire refuses it when
//! either differs from what is saved, so what goes out is what the person saw.
//!
//! Secrets stay in the Keychain: each webhook's token and the WhatsApp Cloud API access token. The
//! settings JSON keeps the rest. Grimoire opens no port for any of this.

use crate::db::{now_ms, Db};
use crate::vault::SecretStore;
use crate::{discord, whatsapp};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, OnceLock};

pub const CHANGED: &str = "chat_channels_changed";
pub const TOOL: &str = "prepare_chat_message";
/// The settings key for `Saved`. Secrets are never in it.
const STATE: &str = "chat_channels";
const API_TOKEN_KEY: &str = "chat_channels:whatsapp_api";
const MAX_DESTINATIONS: usize = 50;
/// Waiting messages per familiar, and from the person.
const MAX_WAITING: usize = 20;
/// Sent and discarded messages kept for the list.
const RECENT: usize = 20;
const LABEL_LIMIT: usize = 80;
const NOTE_LIMIT: usize = 500;
const POISONED: &str = "Chat channel state poisoned";
const INTERRUPTED: &str = "Grimoire quit while sending this. Check whether it arrived before you send it again.";

fn webhook_key(destination_id: &str) -> String {
    format!("chat_channels:discord:{destination_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Discord,
    Whatsapp,
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Service::Discord => "Discord",
            Service::Whatsapp => "WhatsApp",
        }
    }

    fn max_text(self) -> usize {
        match self {
            Service::Discord => discord::MAX_TEXT,
            Service::Whatsapp => whatsapp::MAX_TEXT,
        }
    }
}

/// A place the person added. Messages go only to these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub id: String,
    pub service: Service,
    pub label: String,
    /// Discord: the webhook id. WhatsApp: the number as digits.
    pub address: String,
    /// Discord: the webhook's name. WhatsApp: the number as +digits.
    pub detail: String,
    pub created_at: i64,
}

/// The business number behind the WhatsApp Cloud API connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsappApi {
    pub phone_number_id: String,
    pub number: String,
    pub name: String,
}

/// How a confirmed message leaves: a Discord webhook, the WhatsApp app with the text filled in, or
/// the WhatsApp Cloud API.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    Webhook,
    App,
    Api,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendState {
    Waiting,
    Sending,
    /// The service accepted it.
    Sent,
    /// Opened in WhatsApp for the person to send.
    Opened,
    Discarded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub destination_id: String,
    pub text: String,
    /// The text as first prepared, to tell a familiar what the person changed.
    pub drafted: String,
    /// The familiar that prepared it, or None when the person wrote it.
    pub agent_id: Option<String>,
    pub note: Option<String>,
    pub state: SendState,
    /// Why the last try failed.
    pub error: Option<String>,
    /// The id Discord or WhatsApp gave the message.
    pub receipt: Option<String>,
    pub created_at: i64,
    pub closed_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    destinations: Vec<Destination>,
    whatsapp_api: Option<WhatsappApi>,
    messages: Vec<Message>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageView {
    #[serde(flatten)]
    pub message: Message,
    /// The familiar's name.
    pub from: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatChannelsStatus {
    pub destinations: Vec<Destination>,
    pub whatsapp_api: Option<WhatsappApi>,
    /// Waiting messages, newest first, then recent ones.
    pub messages: Vec<MessageView>,
}

/// What a familiar hears after the person acts on its message: (familiar, text, source label).
pub type Notice = (String, String, &'static str);

fn one_line(text: &str, limit: usize, what: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > limit || text.chars().any(char::is_control) {
        return Err(format!("Give {what} on one line, up to {limit} characters."));
    }
    Ok(text.to_string())
}

fn clean_text(service: Service, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("The message is empty.".into());
    }
    if text.chars().count() > service.max_text() {
        return Err(format!("{} takes up to {} characters in a message.", service.name(), service.max_text()));
    }
    if text.contains('\0') {
        return Err("The message has a character it can't send.".into());
    }
    Ok(text.to_string())
}

fn notice(message: &Message, destination: &Destination) -> Option<Notice> {
    let agent = message.agent_id.clone()?;
    let what = format!("{} message to {}", destination.service.name(), destination.label);
    let (mut text, source) = match message.state {
        SendState::Sent => (format!("The person sent your {what}."), "Message sent"),
        SendState::Opened => (format!("The person opened your {what} in WhatsApp to send it themselves."), "Message sent"),
        _ => return Some((agent, format!("The person discarded your {what}. Don't send it some other way."), "Message discarded")),
    };
    if message.text != message.drafted {
        text.push_str(&format!(" They edited it first. What went out:\n{}", message.text));
    }
    Some((agent, text, source))
}

async fn request(method: &str, url: &str, headers: &[(&str, String)], body: Option<&Value>) -> Result<(u16, Value), String> {
    let answer = crate::connectors::fetch(method, url, headers, body.map(Value::to_string).as_deref()).await?;
    Ok((answer.status, serde_json::from_str(&answer.body).unwrap_or(Value::Null)))
}

pub struct ChatChannels {
    db: Arc<Db>,
    secrets: Arc<dyn SecretStore>,
    /// Discord's API base. Tests point it at a local server.
    discord_api: String,
    /// Meta's Graph API base. Tests point it at a local server.
    graph: String,
    /// Held for each read-change-write of `Saved`, never across a request.
    lock: Mutex<()>,
}

impl ChatChannels {
    fn new(db: Arc<Db>, secrets: Arc<dyn SecretStore>, discord_api: String, graph: String) -> Arc<Self> {
        let channels = Arc::new(ChatChannels { db, secrets, discord_api, graph, lock: Mutex::new(()) });
        // A message still sending when Grimoire quit may or may not have gone out.
        let _ = channels.change(|saved| {
            for message in saved.messages.iter_mut().filter(|m| m.state == SendState::Sending) {
                message.state = SendState::Waiting;
                message.error = Some(INTERRUPTED.into());
            }
            Ok(())
        });
        channels
    }

    fn load(&self) -> Result<Saved, String> {
        Ok(self.db.setting(STATE)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    /// Runs `f` on the saved state and saves it when `f` succeeds.
    fn change<T>(&self, f: impl FnOnce(&mut Saved) -> Result<T, String>) -> Result<T, String> {
        let _held = self.lock.lock().map_err(|_| POISONED)?;
        let mut saved = self.load()?;
        let result = f(&mut saved)?;
        // Waiting and sending messages stay; only the most recent closed ones do.
        saved.messages.sort_by_key(|m| std::cmp::Reverse(m.closed_at.unwrap_or(m.created_at)));
        let mut closed = 0;
        saved.messages.retain(|m| {
            let open = matches!(m.state, SendState::Waiting | SendState::Sending);
            closed += usize::from(!open);
            open || closed <= RECENT
        });
        self.db.set_setting(STATE, &serde_json::to_string(&saved).map_err(|e| e.to_string())?)?;
        Ok(result)
    }

    pub fn status(&self) -> Result<ChatChannelsStatus, String> {
        let saved = {
            let _held = self.lock.lock().map_err(|_| POISONED)?;
            self.load()?
        };
        let mut messages: Vec<MessageView> = saved
            .messages
            .into_iter()
            .map(|message| {
                let from = message.agent_id.as_deref().and_then(|id| self.db.get_agent(id).ok().flatten()).map(|a| a.name);
                MessageView { message, from }
            })
            .collect();
        messages.sort_by_key(|v| (!matches!(v.message.state, SendState::Waiting | SendState::Sending), std::cmp::Reverse(v.message.closed_at.unwrap_or(v.message.created_at))));
        Ok(ChatChannelsStatus { destinations: saved.destinations, whatsapp_api: saved.whatsapp_api, messages })
    }

    // ----- Destinations -----

    fn add(&self, destination: Destination, secret: Option<&str>) -> Result<Destination, String> {
        let added = self.change(|saved| {
            if saved.destinations.len() >= MAX_DESTINATIONS {
                return Err(format!("Keep it to {MAX_DESTINATIONS} destinations."));
            }
            if saved.destinations.iter().any(|d| d.label.eq_ignore_ascii_case(&destination.label)) {
                return Err(format!("You already have a destination named \"{}\". Pick another name.", destination.label));
            }
            if let Some(same) = saved.destinations.iter().find(|d| d.service == destination.service && d.address == destination.address) {
                return Err(format!("That's already here as \"{}\".", same.label));
            }
            if let Some(secret) = secret {
                self.secrets.set(&webhook_key(&destination.id), secret).map_err(|e| format!("Couldn't save it in the Keychain: {e}"))?;
            }
            saved.destinations.push(destination.clone());
            Ok(destination.clone())
        });
        if added.is_err() && secret.is_some() {
            let _ = self.secrets.delete(&webhook_key(&destination.id));
        }
        added
    }

    /// Checks a webhook with Discord, then keeps its id here and its token in the Keychain.
    pub async fn add_discord(&self, url: &str, label: &str) -> Result<Destination, String> {
        let hook = discord::parse_webhook(url)?;
        let redact = |e: String| e.replace(&hook.token, "<token>");
        let (status, reply) = request("GET", &discord::webhook_url(&self.discord_api, &hook), &[("Accept", "application/json".into())], None).await.map_err(redact)?;
        if !(200..300).contains(&status) {
            return Err(redact(discord::error_text(status, &reply)));
        }
        let name = discord::webhook_name(&hook, &reply)?;
        let label = if label.trim().is_empty() { name.clone() } else { label.to_string() };
        let destination = Destination {
            id: uuid::Uuid::new_v4().to_string(),
            service: Service::Discord,
            label: one_line(&label, LABEL_LIMIT, "a name")?,
            address: hook.id.clone(),
            detail: one_line(&name, LABEL_LIMIT, "a name").unwrap_or_else(|_| "Webhook".into()),
            created_at: now_ms(),
        };
        self.add(destination, Some(&hook.token))
    }

    pub fn add_whatsapp(&self, name: &str, number: &str) -> Result<Destination, String> {
        let digits = whatsapp::normalize_number(number)?;
        self.add(
            Destination {
                id: uuid::Uuid::new_v4().to_string(),
                service: Service::Whatsapp,
                label: one_line(name, LABEL_LIMIT, "a name")?,
                detail: whatsapp::display_number(&digits),
                address: digits,
                created_at: now_ms(),
            },
            None,
        )
    }

    /// Removes a destination and its secret, and discards what's waiting for it.
    pub fn remove(&self, id: &str) -> Result<Vec<Notice>, String> {
        let notices = self.change(|saved| {
            let at = saved.destinations.iter().position(|d| d.id == id).ok_or("That destination is already gone.")?;
            if saved.messages.iter().any(|m| m.destination_id == id && m.state == SendState::Sending) {
                return Err("A message to it is sending right now. Try again in a moment.".into());
            }
            let destination = saved.destinations.remove(at);
            let mut notices = Vec::new();
            for message in saved.messages.iter_mut().filter(|m| m.destination_id == id && m.state == SendState::Waiting) {
                message.state = SendState::Discarded;
                message.closed_at = Some(now_ms());
                notices.extend(notice(message, &destination));
            }
            Ok(notices)
        })?;
        self.secrets.delete(&webhook_key(id))?;
        Ok(notices)
    }

    /// Checks a phone number ID and access token with Meta, then keeps the token in the Keychain.
    pub async fn connect_whatsapp_api(&self, phone_number_id: &str, token: &str) -> Result<WhatsappApi, String> {
        let (phone_number_id, token) = (phone_number_id.trim(), token.trim());
        if !whatsapp::valid_phone_number_id(phone_number_id) {
            return Err("Use the phone number ID from WhatsApp, API Setup in Meta's dashboard. It's all digits, and it isn't the phone number.".into());
        }
        if !whatsapp::valid_token(token) {
            return Err("That doesn't look like a Meta access token.".into());
        }
        let redact = |e: String| e.replace(token, "<token>");
        let headers = [("Authorization", format!("Bearer {token}")), ("Accept", "application/json".into())];
        let (status, reply) = request("GET", &whatsapp::phone_number_url(&self.graph, phone_number_id), &headers, None).await.map_err(redact)?;
        if !(200..300).contains(&status) {
            return Err(redact(whatsapp::error_text(&reply)));
        }
        let field = |key: &str| reply[key].as_str().and_then(|v| one_line(v, LABEL_LIMIT, key).ok());
        let api = WhatsappApi { phone_number_id: phone_number_id.into(), number: field("display_phone_number").unwrap_or_default(), name: field("verified_name").unwrap_or_default() };
        self.change(|saved| {
            self.secrets.set(API_TOKEN_KEY, token).map_err(|e| format!("Couldn't save the token in the Keychain: {e}"))?;
            saved.whatsapp_api = Some(api.clone());
            Ok(())
        })?;
        Ok(api)
    }

    pub fn disconnect_whatsapp_api(&self) -> Result<(), String> {
        self.change(|saved| {
            saved.whatsapp_api = None;
            Ok(())
        })?;
        self.secrets.delete(API_TOKEN_KEY)
    }

    // ----- Messages -----

    fn prepare(&self, agent_id: Option<&str>, destination: impl Fn(&Destination) -> bool, text: &str, note: Option<String>) -> Result<(Message, Destination), String> {
        self.change(|saved| {
            let Some(target) = saved.destinations.iter().find(|d| destination(d)).cloned() else {
                let names: Vec<&str> = saved.destinations.iter().map(|d| d.label.as_str()).collect();
                return Err(if names.is_empty() {
                    "The person hasn't added any Discord or WhatsApp destinations in Settings > Channels.".into()
                } else {
                    format!("No destination by that name. The person added: {}.", names.join(", "))
                });
            };
            let waiting = saved.messages.iter().filter(|m| m.state == SendState::Waiting && m.agent_id.as_deref() == agent_id).count();
            if waiting >= MAX_WAITING {
                return Err(format!("{MAX_WAITING} messages are already waiting. Send or discard some first."));
            }
            let text = clean_text(target.service, text)?;
            let message = Message {
                id: uuid::Uuid::new_v4().to_string(),
                destination_id: target.id.clone(),
                drafted: text.clone(),
                text,
                agent_id: agent_id.map(String::from),
                note,
                state: SendState::Waiting,
                error: None,
                receipt: None,
                created_at: now_ms(),
                closed_at: None,
            };
            saved.messages.push(message.clone());
            Ok((message, target))
        })
    }

    /// A message the person wrote in the window. It still waits for their confirmation.
    pub fn compose(&self, destination_id: &str, text: &str) -> Result<Message, String> {
        self.prepare(None, |d| d.id == destination_id, text, None).map(|(m, _)| m)
    }

    /// A message from the familiar `caller`, which comes from the tool connection, never an argument.
    pub fn prepare_for_familiar(&self, caller: &str, arguments: &Value) -> Result<(Message, Destination), String> {
        self.db.get_agent(caller)?.ok_or("Only a familiar can prepare messages.")?;
        let text = |name: &str| arguments.get(name).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let wanted = text("destination").ok_or("Give the destination's name, as the person added it.")?;
        let note = text("note").map(|n| one_line(n, NOTE_LIMIT, "the note")).transpose()?;
        self.prepare(Some(caller), |d| d.label.eq_ignore_ascii_case(wanted) || d.id == wanted, text("text").unwrap_or_default(), note)
    }

    pub fn edit(&self, id: &str, text: &str) -> Result<Message, String> {
        self.change(|saved| {
            let message = saved.messages.iter_mut().find(|m| m.id == id).ok_or("That message no longer exists.")?;
            if message.state != SendState::Waiting {
                return Err("That message was already sent or discarded.".into());
            }
            let service = saved.destinations.iter().find(|d| d.id == message.destination_id).ok_or("Its destination was removed.")?.service;
            message.text = clean_text(service, text)?;
            message.error = None;
            Ok(message.clone())
        })
    }

    pub fn discard(&self, id: &str) -> Result<Option<Notice>, String> {
        self.change(|saved| {
            let message = saved.messages.iter_mut().find(|m| m.id == id).ok_or("That message no longer exists.")?;
            if message.state != SendState::Waiting {
                return Err("That message was already sent or discarded.".into());
            }
            message.state = SendState::Discarded;
            message.closed_at = Some(now_ms());
            Ok(saved.destinations.iter().find(|d| d.id == message.destination_id).and_then(|d| notice(message, d)))
        })
    }

    /// Sends a waiting message the person confirmed. `destination_id` and `text` are what the window
    /// showed them; when either differs from the saved message, nothing goes out. `open` opens a
    /// WhatsApp link for the app route.
    pub async fn confirm(&self, id: &str, destination_id: &str, text: &str, route: Route, open: impl FnOnce(&str) -> Result<(), String>) -> Result<(Message, Option<Notice>), String> {
        let (destination, api) = self.change(|saved| {
            let message = saved.messages.iter_mut().find(|m| m.id == id).ok_or("That message no longer exists.")?;
            if message.state != SendState::Waiting {
                return Err("That message was already sent or discarded.".into());
            }
            if message.destination_id != destination_id || message.text != text {
                return Err("This message changed after you reviewed it. Read it again before you send it.".into());
            }
            let destination = saved.destinations.iter().find(|d| d.id == destination_id).cloned().ok_or("Its destination was removed.")?;
            match (destination.service, route) {
                (Service::Discord, Route::Webhook) | (Service::Whatsapp, Route::App) => {}
                (Service::Whatsapp, Route::Api) if saved.whatsapp_api.is_some() => {}
                (Service::Whatsapp, Route::Api) => return Err("Connect the WhatsApp Cloud API first, or open the message in WhatsApp.".into()),
                _ => return Err(format!("That isn't a way to send to {}.", destination.service.name())),
            }
            message.state = SendState::Sending;
            message.error = None;
            Ok((destination, saved.whatsapp_api.clone()))
        })?;
        let outcome = match (route, api) {
            (Route::Webhook, _) => self.post_discord(&destination, text).await.map(|r| (SendState::Sent, r)),
            (Route::Api, Some(api)) => self.post_whatsapp(&api, &destination, text).await.map(|r| (SendState::Sent, r)),
            (Route::App, _) => open(&whatsapp::chat_link(&destination.address, text)).map(|()| (SendState::Opened, None)),
            (Route::Api, None) => Err("The WhatsApp Cloud API isn't connected.".into()),
        };
        self.change(|saved| {
            let message = saved.messages.iter_mut().find(|m| m.id == id).ok_or("That message no longer exists.")?;
            match &outcome {
                Ok((state, receipt)) => {
                    message.state = *state;
                    message.receipt = receipt.clone();
                    message.closed_at = Some(now_ms());
                }
                Err(e) => {
                    message.state = SendState::Waiting;
                    message.error = Some(e.clone());
                }
            }
            Ok(())
        })?;
        outcome?;
        let message = self.load()?.messages.into_iter().find(|m| m.id == id).ok_or("That message no longer exists.")?;
        let told = notice(&message, &destination);
        Ok((message, told))
    }

    async fn post_discord(&self, destination: &Destination, text: &str) -> Result<Option<String>, String> {
        let token = self.secrets.get(&webhook_key(&destination.id))?.ok_or("The webhook's token is missing from the Keychain. Remove this destination and add it again.")?;
        let hook = discord::Webhook { id: destination.address.clone(), token };
        let redact = |e: String| e.replace(&hook.token, "<token>");
        let url = format!("{}?wait=true", discord::webhook_url(&self.discord_api, &hook));
        let (status, reply) = request("POST", &url, &[("Content-Type", "application/json".into())], Some(&discord::message_body(text))).await.map_err(|e| format!("{} Check whether it arrived before sending again.", redact(e)))?;
        if !(200..300).contains(&status) {
            return Err(redact(discord::error_text(status, &reply)));
        }
        Ok(reply["id"].as_str().map(String::from))
    }

    async fn post_whatsapp(&self, api: &WhatsappApi, destination: &Destination, text: &str) -> Result<Option<String>, String> {
        let token = self.secrets.get(API_TOKEN_KEY)?.ok_or("The WhatsApp access token is missing from the Keychain. Connect the Cloud API again.")?;
        let redact = |e: String| e.replace(&token, "<token>");
        let headers = [("Authorization", format!("Bearer {token}")), ("Content-Type", "application/json".into())];
        let body = whatsapp::message_body(&destination.address, text);
        let (status, reply) = request("POST", &whatsapp::messages_url(&self.graph, &api.phone_number_id), &headers, Some(&body)).await.map_err(|e| format!("{} Check whether it arrived before sending again.", redact(e)))?;
        if !(200..300).contains(&status) {
            return Err(redact(whatsapp::error_text(&reply)));
        }
        Ok(reply["messages"][0]["id"].as_str().map(String::from))
    }
}

// ----- The app -----

static CHANNELS: OnceLock<Arc<ChatChannels>> = OnceLock::new();

fn running() -> Result<&'static Arc<ChatChannels>, String> {
    CHANNELS.get().ok_or_else(|| "Discord and WhatsApp aren't running.".into())
}

pub fn install(db: Arc<Db>, secrets: Arc<dyn SecretStore>) {
    let _ = CHANNELS.set(ChatChannels::new(db, secrets, discord::API.into(), whatsapp::GRAPH.into()));
}

/// Tells a familiar what the person did with its message, now or with its next turn.
fn tell(app: &tauri::AppHandle, notices: Vec<Notice>) {
    use crate::runtime::Sink;
    use tauri::Manager;
    let state = app.state::<crate::AppState>();
    for (agent, text, source) in notices {
        if state.runtime.send(&agent, text.clone(), Some(source)).is_err() {
            if let Ok(row) = crate::runtime::hold(&state.db, &agent, None, &text, source) {
                app.message(&row);
            }
        }
    }
}

fn changed(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let _ = app.emit(CHANGED, ());
}

pub fn definitions() -> Vec<Value> {
    vec![json!({
        "name": TOOL,
        "description": "Prepare a Discord or WhatsApp message for the person to review. Grimoire never sends it on its own: the person reads the exact text and destination, can edit it, and confirms before it goes out. The destination must be one the person added in Settings > Channels; use its name. Returns at once; you get a message when they send or discard it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "destination": { "type": "string", "description": "The destination's name, as the person added it." },
                "text": { "type": "string", "description": "Plain text. Discord takes up to 2,000 characters, WhatsApp 4,096." },
                "note": { "type": "string", "description": "Optional: why you wrote it, in a sentence, for the person." }
            },
            "required": ["destination", "text"]
        }
    })]
}

/// Runs prepare_chat_message for `caller`: saves the message and lets the person know.
pub fn run(app: &tauri::AppHandle, caller: &str, arguments: &Value) -> Result<String, String> {
    let (_, destination) = running()?.prepare_for_familiar(caller, arguments)?;
    changed(app);
    let what = format!("{} message to {}", destination.service.name(), destination.label);
    crate::notify::channel_message_ready(app, caller, &what);
    Ok("Prepared. The person will review it and decide whether to send it.".into())
}

#[tauri::command]
pub async fn chat_channels_status() -> Result<ChatChannelsStatus, String> {
    running()?.status()
}

#[tauri::command]
pub async fn chat_channels_add_discord(app: tauri::AppHandle, url: String, label: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.add_discord(&url, &label).await?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_add_whatsapp(app: tauri::AppHandle, name: String, number: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.add_whatsapp(&name, &number)?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_remove(app: tauri::AppHandle, id: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    let notices = channels.remove(&id)?;
    changed(&app);
    tell(&app, notices);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_connect_whatsapp_api(app: tauri::AppHandle, phone_number_id: String, token: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.connect_whatsapp_api(&phone_number_id, &token).await?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_disconnect_whatsapp_api(app: tauri::AppHandle) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.disconnect_whatsapp_api()?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_compose(app: tauri::AppHandle, destination_id: String, text: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.compose(&destination_id, &text)?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_edit(app: tauri::AppHandle, id: String, text: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    channels.edit(&id, &text)?;
    changed(&app);
    channels.status()
}

#[tauri::command]
pub async fn chat_channels_discard(app: tauri::AppHandle, id: String) -> Result<ChatChannelsStatus, String> {
    let channels = running()?;
    let told = channels.discard(&id)?;
    changed(&app);
    tell(&app, told.into_iter().collect());
    channels.status()
}

/// The person confirmed one message after reading its text and destination.
#[tauri::command]
pub async fn chat_channels_confirm(app: tauri::AppHandle, id: String, destination_id: String, text: String, route: Route) -> Result<ChatChannelsStatus, String> {
    use tauri_plugin_opener::OpenerExt;
    let channels = running()?;
    let opener = app.clone();
    let result = channels.confirm(&id, &destination_id, &text, route, |url| opener.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())).await;
    changed(&app);
    let (_, told) = result?;
    tell(&app, told.into_iter().collect());
    channels.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Agent, Avatar, Provider};
    use crate::vault::MemoryStore;
    use std::collections::HashMap;
    use tokio::net::TcpListener;

    const HOOK_ID: &str = "123456789012345678";
    const HOOK_TOKEN: &str = "abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_";
    const META_TOKEN: &str = "EAAGm0PX4ZCpsBAfakefakefakefake";
    const PHONE_ID: &str = "106540352242922";

    #[derive(Debug, Clone)]
    struct Call {
        method: String,
        path: String,
        query: String,
        authorization: Option<String>,
        body: Value,
    }

    /// A local stand-in for Discord and the Graph API: it records each request and answers from a
    /// table of "METHOD /path" replies, or 404.
    #[derive(Clone, Default)]
    struct FakeApi {
        calls: Arc<Mutex<Vec<Call>>>,
        replies: Arc<Mutex<HashMap<String, (u16, Value)>>>,
    }

    impl FakeApi {
        async fn start(&self) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let api = self.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else { continue };
                    let api = api.clone();
                    tokio::spawn(async move {
                        let Ok(request) = crate::http::read_request(&mut stream, 1 << 20, |_| Ok(())).await else { return };
                        let head = request.head;
                        let key = format!("{} {}", head.method, head.path);
                        api.calls.lock().unwrap().push(Call {
                            method: head.method,
                            path: head.path,
                            query: head.query,
                            authorization: head.authorization,
                            body: serde_json::from_slice(&request.body).unwrap_or(Value::Null),
                        });
                        let (status, reply) = api.replies.lock().unwrap().get(&key).cloned().unwrap_or((404, json!({ "message": "Unknown" })));
                        crate::http::reply(&mut stream, &format!("{status} X"), "application/json", reply.to_string().as_bytes()).await;
                    });
                }
            });
            address
        }

        fn answer(&self, key: &str, status: u16, reply: Value) {
            self.replies.lock().unwrap().insert(key.into(), (status, reply));
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    struct Setup {
        channels: Arc<ChatChannels>,
        api: FakeApi,
        db: Arc<Db>,
        secrets: Arc<MemoryStore>,
    }

    async fn setup() -> Setup {
        let db = Arc::new(Db::open_in_memory().unwrap());
        db.insert_agent(&Agent {
            id: "scribe".into(),
            name: "Scribe".into(),
            provider: Provider::Claude,
            model: None,
            workspace: "/tmp/scribe".into(),
            access: Access::Workspace,
            session_id: None,
            avatar: Avatar::for_seed("scribe"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        })
        .unwrap();
        let secrets = Arc::new(MemoryStore::new());
        let api = FakeApi::default();
        let address = api.start().await;
        api.answer(&format!("GET /discord/webhooks/{HOOK_ID}/{HOOK_TOKEN}"), 200, json!({ "id": HOOK_ID, "type": 1, "name": "Grimoire", "channel_id": "1", "guild_id": "2" }));
        api.answer(&format!("POST /discord/webhooks/{HOOK_ID}/{HOOK_TOKEN}"), 200, json!({ "id": "9001", "content": "x" }));
        api.answer(&format!("GET /graph/{PHONE_ID}"), 200, json!({ "id": PHONE_ID, "display_phone_number": "+1 555 010 0000", "verified_name": "Nik's Familiars" }));
        api.answer(&format!("POST /graph/{PHONE_ID}/messages"), 200, json!({ "messaging_product": "whatsapp", "messages": [{ "id": "wamid.ABC" }] }));
        let channels = ChatChannels::new(db.clone(), secrets.clone(), format!("{address}/discord"), format!("{address}/graph"));
        Setup { channels, api, db, secrets }
    }

    fn hook_url() -> String {
        format!("https://discord.com/api/webhooks/{HOOK_ID}/{HOOK_TOKEN}")
    }

    fn no_open(_: &str) -> Result<(), String> {
        panic!("nothing should open")
    }

    #[tokio::test]
    async fn a_discord_message_goes_out_once_and_only_as_previewed() {
        let s = setup().await;
        let hook = s.channels.add_discord(&hook_url(), "").await.unwrap();
        assert_eq!((hook.label.as_str(), hook.detail.as_str(), hook.address.as_str()), ("Grimoire", "Grimoire", HOOK_ID));
        assert_eq!(s.secrets.get(&webhook_key(&hook.id)).unwrap().as_deref(), Some(HOOK_TOKEN));
        assert!(!s.db.setting(STATE).unwrap().unwrap().contains(HOOK_TOKEN), "the token stays out of the database");

        let message = s.channels.compose(&hook.id, "  @everyone the build is green  ").unwrap();
        assert_eq!(message.text, "@everyone the build is green");
        assert_eq!(s.api.calls().len(), 1, "composing sends nothing");

        let refused = s.channels.confirm(&message.id, &hook.id, "something else", Route::Webhook, no_open).await;
        assert!(refused.unwrap_err().contains("changed after you reviewed it"));
        assert!(s.channels.confirm(&message.id, &hook.id, &message.text, Route::App, no_open).await.unwrap_err().contains("isn't a way"));
        assert_eq!(s.api.calls().len(), 1);

        let (sent, told) = s.channels.confirm(&message.id, &hook.id, &message.text, Route::Webhook, no_open).await.unwrap();
        assert_eq!((sent.state, sent.receipt.as_deref(), told), (SendState::Sent, Some("9001"), None));
        let post = s.api.calls().pop().unwrap();
        assert_eq!((post.method.as_str(), post.path.as_str(), post.query.as_str()), ("POST", format!("/discord/webhooks/{HOOK_ID}/{HOOK_TOKEN}").as_str(), "wait=true"));
        assert_eq!(post.body, json!({ "content": "@everyone the build is green", "allowed_mentions": { "parse": [] } }));

        assert!(s.channels.confirm(&message.id, &hook.id, &message.text, Route::Webhook, no_open).await.unwrap_err().contains("already sent"));
        assert_eq!(s.api.calls().len(), 2, "a second confirm sends nothing");
    }

    #[tokio::test]
    async fn a_bad_webhook_makes_no_request_and_errors_never_carry_the_token() {
        let s = setup().await;
        assert!(s.channels.add_discord("https://evil.example/api/webhooks/1/2", "x").await.is_err());
        assert!(s.api.calls().is_empty());

        let hook = s.channels.add_discord(&hook_url(), "Team chat").await.unwrap();
        assert!(s.channels.add_discord(&hook_url(), "Again").await.unwrap_err().contains("already here as \"Team chat\""));
        assert!(s.channels.add_whatsapp("team CHAT", "+15550109999").unwrap_err().contains("already have a destination named"));

        // A server that echoes the path back, token and all.
        s.api.answer(&format!("POST /discord/webhooks/{HOOK_ID}/{HOOK_TOKEN}"), 400, json!({ "message": format!("Bad webhook {HOOK_TOKEN}") }));
        let message = s.channels.compose(&hook.id, "hi").unwrap();
        let error = s.channels.confirm(&message.id, &hook.id, "hi", Route::Webhook, no_open).await.unwrap_err();
        assert!(!error.contains(HOOK_TOKEN) && error.contains("<token>"), "{error}");
        let waiting = &s.channels.status().unwrap().messages[0].message;
        assert_eq!((waiting.state, waiting.error.as_deref()), (SendState::Waiting, Some(error.as_str())), "a failed send waits to be tried again");
    }

    #[tokio::test]
    async fn whatsapp_opens_the_app_with_the_text_and_makes_no_request() {
        let s = setup().await;
        let mom = s.channels.add_whatsapp("Mom", "+1 (555) 010-9999").unwrap();
        assert_eq!((mom.address.as_str(), mom.detail.as_str()), ("15550109999", "+15550109999"));
        let message = s.channels.compose(&mom.id, "Running late, home by 7").unwrap();
        assert!(s.channels.confirm(&message.id, &mom.id, &message.text, Route::Api, no_open).await.unwrap_err().contains("Connect the WhatsApp Cloud API first"));

        let opened = Mutex::new(String::new());
        let open = |url: &str| {
            *opened.lock().unwrap() = url.to_string();
            Ok(())
        };
        let (done, _) = s.channels.confirm(&message.id, &mom.id, &message.text, Route::App, open).await.unwrap();
        assert_eq!(opened.lock().unwrap().as_str(), "https://wa.me/15550109999?text=Running%20late%2C%20home%20by%207");
        assert_eq!(done.state, SendState::Opened);
        assert!(s.api.calls().is_empty());

        let again = s.channels.compose(&mom.id, "Second").unwrap();
        let failed = s.channels.confirm(&again.id, &mom.id, "Second", Route::App, |_| Err("No app to open it".into())).await;
        assert_eq!(failed.unwrap_err(), "No app to open it");
        assert_eq!(s.channels.status().unwrap().messages[0].message.state, SendState::Waiting);
    }

    #[tokio::test]
    async fn the_cloud_api_sends_with_the_token_only_to_meta() {
        let s = setup().await;
        assert!(s.channels.connect_whatsapp_api("+1 555 010 0000", META_TOKEN).await.unwrap_err().contains("phone number ID"));
        assert!(s.api.calls().is_empty());
        let api = s.channels.connect_whatsapp_api(PHONE_ID, META_TOKEN).await.unwrap();
        assert_eq!((api.number.as_str(), api.name.as_str()), ("+1 555 010 0000", "Nik's Familiars"));
        let check = s.api.calls().pop().unwrap();
        assert_eq!((check.path.as_str(), check.authorization.as_deref()), (format!("/graph/{PHONE_ID}").as_str(), Some(format!("Bearer {META_TOKEN}").as_str())));
        assert_eq!(s.secrets.get(API_TOKEN_KEY).unwrap().as_deref(), Some(META_TOKEN));
        assert!(!s.db.setting(STATE).unwrap().unwrap().contains(META_TOKEN));

        let sam = s.channels.add_whatsapp("Sam", "+44 7700 900123").unwrap();
        let message = s.channels.compose(&sam.id, "Lunch at 1?").unwrap();
        let (sent, _) = s.channels.confirm(&message.id, &sam.id, "Lunch at 1?", Route::Api, no_open).await.unwrap();
        assert_eq!((sent.state, sent.receipt.as_deref()), (SendState::Sent, Some("wamid.ABC")));
        let post = s.api.calls().pop().unwrap();
        assert_eq!(post.path, format!("/graph/{PHONE_ID}/messages"));
        assert_eq!(post.body["to"], "447700900123");
        assert_eq!(post.body["text"]["body"], "Lunch at 1?");

        s.api.answer(&format!("POST /graph/{PHONE_ID}/messages"), 400, json!({ "error": { "code": 131047, "message": "Re-engagement message" } }));
        let late = s.channels.compose(&sam.id, "Still on?").unwrap();
        assert!(s.channels.confirm(&late.id, &sam.id, "Still on?", Route::Api, no_open).await.unwrap_err().contains("24 hours"));

        s.channels.disconnect_whatsapp_api().unwrap();
        assert_eq!(s.secrets.get(API_TOKEN_KEY).unwrap(), None);
        assert!(s.channels.confirm(&late.id, &sam.id, "Still on?", Route::Api, no_open).await.unwrap_err().contains("Connect the WhatsApp Cloud API first"));
    }

    #[tokio::test]
    async fn a_familiar_only_prepares_and_hears_what_the_person_did() {
        let s = setup().await;
        assert!(s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Mom", "text": "hi" })).unwrap_err().contains("hasn't added any"));
        let hook = s.channels.add_discord(&hook_url(), "Team chat").await.unwrap();
        let mom = s.channels.add_whatsapp("Mom", "+15550109999").unwrap();
        assert!(s.channels.prepare_for_familiar("ghost", &json!({ "destination": "Mom", "text": "hi" })).unwrap_err().contains("Only a familiar"));
        assert!(s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Dad", "text": "hi" })).unwrap_err().contains("Team chat, Mom"));
        assert!(s.channels.prepare_for_familiar("scribe", &json!({ "destination": "team chat", "text": "x".repeat(2001) })).unwrap_err().contains("2000"));
        let calls = s.api.calls().len();

        let (message, _) = s.channels.prepare_for_familiar("scribe", &json!({ "destination": "team chat", "text": "Deploy done", "note": "You asked me to tell the team." })).unwrap();
        assert_eq!((message.agent_id.as_deref(), message.note.as_deref(), message.state), (Some("scribe"), Some("You asked me to tell the team."), SendState::Waiting));
        assert_eq!(s.channels.status().unwrap().messages[0].from.as_deref(), Some("Scribe"));
        assert_eq!(s.api.calls().len(), calls, "preparing sends nothing");

        let edited = s.channels.edit(&message.id, "Deploy done, all green").unwrap();
        assert!(s.channels.confirm(&message.id, &hook.id, "Deploy done", Route::Webhook, no_open).await.unwrap_err().contains("changed after"));
        let (_, told) = s.channels.confirm(&message.id, &hook.id, &edited.text, Route::Webhook, no_open).await.unwrap();
        let (agent, text, source) = told.unwrap();
        assert_eq!((agent.as_str(), source), ("scribe", "Message sent"));
        assert_eq!(text, "The person sent your Discord message to Team chat. They edited it first. What went out:\nDeploy done, all green");

        let (other, _) = s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Mom", "text": "Call me" })).unwrap();
        let (_, text, _) = s.channels.discard(&other.id).unwrap().unwrap();
        assert_eq!(text, "The person discarded your WhatsApp message to Mom. Don't send it some other way.");
        assert!(s.channels.discard(&other.id).unwrap_err().contains("already"));

        let (last, _) = s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Mom", "text": "Last one" })).unwrap();
        let notices = s.channels.remove(&mom.id).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(s.channels.status().unwrap().messages.iter().find(|v| v.message.id == last.id).unwrap().message.state, SendState::Discarded);
        s.channels.remove(&hook.id).unwrap();
        assert_eq!(s.secrets.get(&webhook_key(&hook.id)).unwrap(), None, "removing a webhook removes its token");
    }

    #[tokio::test]
    async fn caps_waiting_messages_and_a_send_cut_short_waits_after_a_restart() {
        let s = setup().await;
        let mom = s.channels.add_whatsapp("Mom", "+15550109999").unwrap();
        for _ in 0..MAX_WAITING {
            s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Mom", "text": "x" })).unwrap();
        }
        assert!(s.channels.prepare_for_familiar("scribe", &json!({ "destination": "Mom", "text": "x" })).unwrap_err().contains("already waiting"));
        let mine = s.channels.compose(&mom.id, "From me").unwrap();

        s.channels
            .change(|saved| {
                saved.messages.iter_mut().find(|m| m.id == mine.id).unwrap().state = SendState::Sending;
                Ok(())
            })
            .unwrap();
        assert!(s.channels.remove(&mom.id).unwrap_err().contains("sending right now"));
        let restarted = ChatChannels::new(s.db.clone(), s.secrets.clone(), "http://unused".into(), "http://unused".into());
        let message = restarted.status().unwrap().messages.into_iter().find(|v| v.message.id == mine.id).unwrap().message;
        assert_eq!((message.state, message.error.as_deref()), (SendState::Waiting, Some(INTERRUPTED)));
    }

    #[test]
    fn the_tool_takes_a_destination_name_and_text() {
        let tool = &definitions()[0];
        assert_eq!(tool["name"], TOOL);
        assert_eq!(tool["inputSchema"]["required"], json!(["destination", "text"]));
    }
}
