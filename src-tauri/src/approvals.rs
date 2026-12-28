//! Questions a familiar's action puts to the person: "Researcher wants to use the github.com
//! password". The request waits here until someone answers in a Grimoire window or it times out.

use crate::db::Db;
use crate::vault::{ItemInput, SecretStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

pub const TIMEOUT: Duration = Duration::from_secs(120);
/// Finding a key or a password takes longer than saying yes.
const SECRET_TIMEOUT: Duration = Duration::from_secs(10 * 60);

const GONE: &str = "That request has already been answered or timed out.";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Once,
    Always,
    Deny,
}

/// The vault item a familiar asked the person to add.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSecret {
    pub kind: crate::vault::Kind,
    pub name: String,
    pub site: Option<String>,
    pub username: Option<String>,
    /// Filled when the person doesn't want it saved.
    #[serde(skip)]
    pub unsaved: Arc<OnceLock<Unsaved>>,
}

/// A password or key to use once: the pipe that holds it, never the value.
#[derive(Debug)]
pub struct Unsaved {
    pub pipe: PathBuf,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub agent_id: String,
    /// "vault", "secret", "command", "file", "tool", or "familiar".
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    /// Whether "Always allow" makes sense for this request.
    pub can_remember: bool,
    /// What to type in, on a "secret" request.
    pub secret: Option<NewSecret>,
}

#[derive(Default)]
pub struct Approvals {
    pending: Mutex<HashMap<String, Pending>>,
}

struct Pending {
    request: Request,
    /// Keep the conversation private. Windows and notifications identify the familiar by its usual id.
    chat: Option<String>,
    answer: oneshot::Sender<Decision>,
}

/// A question on screen. Dropping it takes it down.
struct Card<'a> {
    approvals: &'a Approvals,
    app: &'a AppHandle,
    request: Request,
}

impl Drop for Card<'_> {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.approvals.pending.lock() {
            pending.remove(&self.request.id);
        }
        let _ = self.app.emit("approval_closed", &self.request.id);
        crate::notify::approval_closed(&self.request);
    }
}

impl Approvals {
    /// Asks every window and waits for an answer. No answer in time counts as a denial, and dropping
    /// this before then takes the question down.
    pub async fn ask(&self, app: &AppHandle, request: Request) -> Decision {
        self.ask_in(app, request, None).await
    }

    pub async fn ask_in(&self, app: &AppHandle, request: Request, chat: Option<&str>) -> Decision {
        let rx = self.wait_for(request.clone(), chat);
        let card = Card { approvals: self, app, request };
        let _ = app.emit("approval_requested", &card.request);
        crate::notify::approval_requested(app, &card.request);
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
        let limit = if card.request.secret.is_some() { SECRET_TIMEOUT } else { TIMEOUT };
        tokio::time::timeout(limit, rx).await.ok().and_then(Result::ok).unwrap_or(Decision::Deny)
    }

    pub(crate) fn wait_for(&self, request: Request, chat: Option<&str>) -> oneshot::Receiver<Decision> {
        let (answer, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request.id.clone(), Pending { request, chat: chat.map(str::to_owned), answer });
        rx
    }

    pub fn waiting_in(&self, agent_id: &str, chat: &str) -> bool {
        self.pending.lock().unwrap().values().any(|p| p.request.agent_id == agent_id && p.chat.as_deref() == Some(chat))
    }

    pub fn answer(&self, id: &str, decision: Decision) -> Result<(), String> {
        // A yes from a notification or the phone brings no value to save.
        if decision != Decision::Deny && self.secret_wanted(id).is_ok() {
            return Err("Type this one into its card in Grimoire on your Mac.".into());
        }
        self.settle(id, decision)
    }

    fn settle(&self, id: &str, decision: Decision) -> Result<(), String> {
        let pending = self.pending.lock().unwrap().remove(id).ok_or(GONE)?;
        pending.answer.send(decision).map_err(|_| GONE.into())
    }

    /// What a waiting request wants the person to type in.
    fn secret_wanted(&self, id: &str) -> Result<NewSecret, String> {
        self.pending.lock().unwrap().get(id).and_then(|p| p.request.secret.clone()).ok_or(GONE.into())
    }

    /// Puts what the person typed in a one-time pipe without saving it, then lets the familiar go on.
    pub fn use_secret(&self, id: &str, username: Option<String>, value: &str) -> Result<(), String> {
        let wanted = self.secret_wanted(id)?;
        let field = wanted.kind.fields()[0];
        let value = crate::vault::typed(field, value);
        if value.is_empty() {
            return Err(format!("Add the {field}."));
        }
        let pipe = crate::vault::hand_off(value.to_string(), crate::vault::HAND_OFF_TTL)?;
        let username = username.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
        // Another window's answer got there first, or the request ended: nobody will read this pipe.
        let taken = wanted.unsaved.set(Unsaved { pipe: pipe.clone(), username }).map_err(|_| GONE.to_string());
        taken.and_then(|()| self.settle(id, Decision::Once)).inspect_err(|_| {
            let _ = std::fs::remove_file(&pipe);
        })
    }

    /// Takes down what a familiar asked the person to type in, once it's stopped. Its CLI can stay
    /// open for the next turn, so the tool call doesn't end by itself.
    pub fn withdraw_secrets(&self, agent_id: &str) {
        for request in self.waiting().into_iter().filter(|r| r.secret.is_some() && r.agent_id == agent_id) {
            let _ = self.settle(&request.id, Decision::Deny);
        }
    }

    /// Saves what the person typed as a vault item with the request's id, then lets the familiar go
    /// on. When saving fails the card stays, so they can try again.
    pub fn save_secret(&self, db: &Db, store: &dyn SecretStore, id: &str, username: Option<String>, value: String) -> Result<(), String> {
        let wanted = self.secret_wanted(id)?;
        let secret = serde_json::Map::from_iter([(wanted.kind.fields()[0].to_string(), value.into())]);
        let input = ItemInput { id: None, kind: wanted.kind, name: wanted.name, site: wanted.site, username, secret };
        crate::vault::save_as(db, store, input, id.to_string())?;
        // Timed out while saving: the item is in the vault all the same.
        let _ = self.settle(id, Decision::Once);
        Ok(())
    }

    /// Requests still waiting, for a window that opens after they were sent.
    pub fn waiting(&self) -> Vec<Request> {
        self.pending.lock().unwrap().values().map(|p| p.request.clone()).collect()
    }
}
