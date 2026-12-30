use crate::attachments::{Attachment, Staged};
use crate::calls;
use crate::db::{Agent, Db, Message, Provider};
use crate::providers::{claude::Claude, codex::Codex, Lane, LaneSession, ProviderEvent};
use crate::side::SideSink;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

const UI_FLUSH: Duration = Duration::from_millis(50);
const DB_FLUSH: Duration = Duration::from_millis(750);

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DeltaPayload<'a> {
    agent_id: &'a str,
    message_id: i64,
    chunk: &'a str,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatusPayload<'a> {
    agent_id: &'a str,
    busy: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TurnOutcome {
    Done(String),
    Stopped,
    Failed(String),
}

type Reply = oneshot::Sender<TurnOutcome>;

struct Job {
    message_id: i64,
    text: String,
    source: Option<String>,
    attachments: Vec<Attachment>,
    reply: Option<Reply>,
    /// Set for something said on a voice call. The phone sends true once it has the reply to read aloud,
    /// and false when the call ends first.
    heard: Option<oneshot::Receiver<bool>>,
}

/// Saves `text` as a message from `source` in `chat`, or in the familiar's current chat when `chat` is
/// none or was deleted, for the person to see. It also queues the text for the familiar's next turn in
/// that chat, since a stored message never reaches the CLI on its own. For results that come back while
/// the familiar can't take a turn there.
pub fn hold(db: &Db, agent_id: &str, chat: Option<&str>, text: &str, source: &str) -> Result<Message, String> {
    let row = match chat.and_then(|chat| db.insert_message_in(chat, agent_id, "user", text, "done", Some(source)).ok()) {
        Some(row) => row,
        None => db.insert_message_from(agent_id, "user", text, "done", Some(source))?,
    };
    hold_result(db, row.id)?;
    Ok(row)
}

pub(crate) fn hold_result(db: &Db, id: i64) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "INSERT INTO pending_notes (agent_id, chat_id, source, text, created_at)
             SELECT agent_id, chat_id, source, text, created_at FROM messages WHERE id = ?1",
            [id],
        )?;
        Ok(())
    })
}

/// What goes before the familiar's next turn in its current chat: the person's ledger edits, then the
/// held messages for that chat it hasn't seen. Keep their ids until the provider accepts the turn.
fn turn_notes(db: &Db, agent: &Agent) -> (Vec<String>, Vec<i64>) {
    // A resumed chat keeps its old system prompt, so pass on the person's ledger edits here.
    let mut notes: Vec<String> = crate::ledger::turn_note(db, agent).into_iter().collect();
    let chat = crate::chats::current(db, &agent.id).ok().flatten();
    let held: Vec<(i64, String, String)> = db
        .with(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT id, source, text FROM pending_notes WHERE agent_id = ?1 AND (chat_id IS ?2 OR chat_id IS NULL) ORDER BY id",
            )?;
            let rows = stmt.query_map(rusqlite::params![agent.id, chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    let ids = held.iter().map(|(id, ..)| *id).collect();
    notes.extend(held.into_iter().map(|(_, source, text)| {
        format!("(Grimoire: this message, {source}, came in while you couldn't take a turn.)\n{text}")
    }));
    (notes, ids)
}

/// Whether a message from `source` that couldn't start a turn waits for the next one: results from
/// helpers and other familiars do. Commands and scheduled work never replay.
pub(crate) fn keeps_result(source: Option<&str>) -> bool {
    source.is_some_and(|s| s.starts_with(crate::helpers::SOURCE) || s.starts_with(crate::delegation::REPLY_SOURCE))
}

fn clear_notes(db: &Db, ids: &[i64]) {
    let _ = db.with(|c| {
        let mut stmt = c.prepare_cached("DELETE FROM pending_notes WHERE id = ?1")?;
        ids.iter().try_for_each(|id| stmt.execute(rusqlite::params![id]).map(|_| ()))
    });
}

pub const RITUAL_SOURCE: &str = "Ritual: ";
pub const SPELL_SOURCE: &str = "Spell: ";

/// Who started a turn, for usage: the person, a ritual, or a spell, from the message's source label.
pub fn origin_of(source: Option<&str>) -> &'static str {
    match source {
        Some(s) if s.starts_with(RITUAL_SOURCE) => "ritual",
        Some(s) if s.starts_with(SPELL_SOURCE) => "spell",
        _ => "you",
    }
}

#[derive(Default)]
struct AgentState {
    busy: bool,
    queue: VecDeque<Job>,
    /// Set by a stop. A turn still checking its Mac sees it before it starts the CLI.
    stop_requested: bool,
    tool_signature: Option<String>,
}

pub struct Runtime {
    db: Arc<Db>,
    app: AppHandle,
    codex: Arc<Codex>,
    /// Codex app servers on other Macs, one per host and workspace, since each runs in its workspace.
    remote_codex: Mutex<HashMap<(String, String), Arc<Codex>>>,
    claude: Claude,
    local: Arc<crate::providers::local::Local>,
    clis: Arc<crate::providers::agent::Agents>,
    agents: Mutex<HashMap<String, AgentState>>,
    /// One turn at a time in each side conversation, by lane key.
    sides: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// What was said on calls and hasn't been answered yet, by message id.
    calls: Mutex<HashMap<i64, oneshot::Sender<bool>>>,
}

pub trait Sink: Send + Sync {
    fn message(&self, message: &Message);
    fn delta(&self, agent_id: &str, message_id: i64, chunk: &str);
    fn model(&self, agent_id: &str, model: &str);
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ModelPayload<'a> {
    agent_id: &'a str,
    model: &'a str,
}

impl Sink for AppHandle {
    fn message(&self, message: &Message) {
        let _ = self.emit("message", message);
        crate::link::record("message", || crate::link::message_value(message));
    }

    fn delta(&self, agent_id: &str, message_id: i64, chunk: &str) {
        let _ = self.emit("delta", DeltaPayload { agent_id, message_id, chunk });
        crate::link::record("delta", || serde_json::json!(DeltaPayload { agent_id, message_id, chunk }));
    }

    fn model(&self, agent_id: &str, model: &str) {
        let _ = self.emit("agent_model", ModelPayload { agent_id, model });
        crate::link::record("model", || serde_json::json!(ModelPayload { agent_id, model }));
    }
}

impl Runtime {
    pub fn new(db: Arc<Db>, app: AppHandle) -> Arc<Self> {
        Arc::new(Runtime {
            db,
            app,
            codex: Arc::new(Codex::default()),
            remote_codex: Mutex::new(HashMap::new()),
            claude: Claude::default(),
            local: Arc::default(),
            clis: Arc::default(),
            agents: Mutex::new(HashMap::new()),
            sides: Mutex::new(HashMap::new()),
            calls: Mutex::new(HashMap::new()),
        })
    }

    /// The Codex app server a familiar's turns go to: the local one, or one on its host.
    fn codex_for(&self, agent: &Agent) -> Arc<Codex> {
        let Some(host) = &agent.host else { return self.codex.clone() };
        let Ok(mut remote) = self.remote_codex.lock() else { return Arc::new(Codex::on(host)) };
        remote.entry((host.clone(), agent.workspace.clone())).or_insert_with(|| Arc::new(Codex::on(host))).clone()
    }

    fn all_codex(&self) -> Vec<Arc<Codex>> {
        let mut all = vec![self.codex.clone()];
        if let Ok(remote) = self.remote_codex.lock() {
            all.extend(remote.values().cloned());
        }
        all
    }

    pub fn busy_agents(&self) -> Vec<String> {
        self.agents
            .lock()
            .map(|a| a.iter().filter(|(_, s)| s.busy).map(|(id, _)| id.clone()).collect())
            .unwrap_or_default()
    }

    pub fn memory_changed(&self) {
        let _ = self.app.emit("memory_changed", ());
    }

    fn jobs_changed(&self) {
        let _ = self.app.emit(crate::jobs::CHANGED, ());
    }

    fn set_busy(&self, agent_id: &str, busy: bool) {
        let _ = self.app.emit("agent_status", StatusPayload { agent_id, busy });
        crate::link::record("status", || serde_json::json!(StatusPayload { agent_id, busy }));
        crate::tray::agent_status(&self.app, agent_id, busy);
    }

    pub(crate) fn wake_scheduler(&self) {
        if let Some(state) = self.app.try_state::<crate::AppState>() {
            state.scheduler.changed();
        }
    }

    pub fn send(self: &Arc<Self>, agent_id: &str, text: String, source: Option<&str>) -> Result<Message, String> {
        self.enqueue(agent_id, text, source, Staged::default(), None, false)
    }

    /// Sends what the person said on a voice call. It and the reply stay out of the chat (see `calls`).
    pub fn send_call(self: &Arc<Self>, agent_id: &str, text: String, source: Option<&str>) -> Result<Message, String> {
        self.enqueue(agent_id, text, source, Staged::default(), None, true)
    }

    /// Warms a local Codex familiar ahead of a voice call's first turn.
    pub fn start_call(self: &Arc<Self>, agent_id: &str) {
        if self.is_busy(agent_id) {
            return;
        }
        let Ok(Some(agent)) = self.db.get_agent(agent_id) else { return };
        if agent.provider != Provider::Codex || agent.host.is_some() {
            return;
        }
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            if runtime.is_busy(&agent.id) {
                return;
            }
            runtime.sync_tools(&agent).await;
            let _ = runtime.codex.warm(&agent).await;
        });
    }

    /// Whether the person on a call gets to hear the reply to `message_id`. If not, it goes in the chat,
    /// even when the phone thought at first that they would.
    pub fn heard(&self, agent_id: &str, message_id: i64, heard: bool) {
        if !matches!(self.db.message(message_id), Ok(Some(message)) if message.agent_id == agent_id) {
            return;
        }
        match self.calls.lock().ok().and_then(|mut calls| calls.remove(&message_id)) {
            Some(waiting) => drop(waiting.send(heard)),
            None if !heard => self.show_call(agent_id, message_id),
            None => {}
        }
    }

    /// Sends a message from the composer, with the files it staged.
    pub fn send_with(self: &Arc<Self>, agent_id: &str, text: String, source: Option<&str>, staged: Staged) -> Result<Message, String> {
        self.enqueue(agent_id, text, source, staged, None, false)
    }

    pub async fn send_and_wait(self: &Arc<Self>, agent_id: &str, text: String, source: Option<&str>) -> TurnOutcome {
        let (tx, rx) = oneshot::channel();
        if let Err(e) = self.enqueue(agent_id, text, source, Staged::default(), Some(tx), false) {
            return TurnOutcome::Failed(e);
        }
        rx.await.unwrap_or(TurnOutcome::Stopped)
    }

    fn enqueue(
        self: &Arc<Self>,
        agent_id: &str,
        text: String,
        source: Option<&str>,
        staged: Staged,
        reply: Option<Reply>,
        call: bool,
    ) -> Result<Message, String> {
        let agent = self.db.get_agent(agent_id)?.ok_or("That familiar no longer exists.")?;
        if agent.provider.text_only() && !staged.is_empty() {
            return Err("This familiar accepts text only. Remove the attachments and try again.".into());
        }
        if agent.host.is_some() && !staged.is_empty() {
            return Err("Attachments can't reach a familiar on another Mac yet. Send the message without them.".into());
        }
        if let Err(reason) = crate::budgets::check_turn(&self.db, agent_id) {
            // Spells and rituals have no composer to show the refusal, so it goes in the chat.
            if source.is_some() {
                if let Ok(message) = self.db.insert_message(agent_id, "error", &reason, "done") {
                    self.app.message(&message);
                }
            }
            return Err(reason);
        }
        let mut agents = self.agents.lock().map_err(|_| "runtime state poisoned")?;
        let state = agents.entry(agent_id.to_string()).or_default();
        let status = if state.busy { "queued" } else { "done" };
        let mut message = self.db.insert_message_from(agent_id, if call { calls::HEARD } else { "user" }, &text, status, source)?;
        message.attachments = staged.store(&self.db, message.id).inspect_err(|_| crate::attachments::drop_message(&self.db, message.id))?;
        self.app.message(&message);
        let _ = crate::jobs::queue(&self.db, message.id, !state.busy);
        self.jobs_changed();
        let attachments = message.attachments.clone();
        let heard = match self.calls.lock() {
            Ok(mut calls) if call => {
                let (tx, rx) = oneshot::channel();
                calls.insert(message.id, tx);
                Some(rx)
            }
            _ => None,
        };
        let job = Job { message_id: message.id, text, source: source.map(String::from), attachments, reply, heard };
        if state.busy {
            state.queue.push_back(job);
        } else {
            state.busy = true;
            drop(agents);
            self.set_busy(agent_id, true);
            self.spawn_turn(agent_id.to_string(), job);
        }
        Ok(message)
    }

    fn drain_queue(&self, agent_id: &str, outcome: &TurnOutcome) -> Result<(), String> {
        let stopped = matches!(outcome, TurnOutcome::Stopped);
        let cancelled: Vec<Job> = {
            let mut agents = self.agents.lock().map_err(|_| "runtime state poisoned")?;
            agents
                .get_mut(agent_id)
                .map(|s| {
                    s.stop_requested = stopped && s.busy;
                    s.queue.drain(..).collect()
                })
                .unwrap_or_default()
        };
        for job in cancelled {
            self.update_status(job.message_id, if stopped { "cancelled" } else { "paused" });
            let _ = crate::jobs::end(&self.db, job.message_id);
            self.jobs_changed();
            crate::telegram::turn_ended(agent_id, job.message_id, outcome);
            if job.heard.is_some() {
                self.show_call(agent_id, job.message_id);
            }
            if let Some(reply) = job.reply {
                let _ = reply.send(outcome.clone());
            }
        }
        Ok(())
    }

    pub async fn stop(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        self.drain_queue(agent_id, &TurnOutcome::Stopped)?;
        crate::permissions::withdraw_secrets(agent_id);
        match self.db.get_agent(agent_id)? {
            Some(agent) if agent.provider.text_only() => {
                self.local.stop(agent_id);
                Ok(())
            }
            Some(agent) if agent.provider == Provider::Codex => self.codex_for(&agent).stop(agent_id).await,
            Some(_) => {
                self.clis.stop(agent_id);
                self.claude.stop(agent_id).await;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Clears a pending stop for `agent_id`, returning whether there was one.
    fn take_stop(&self, agent_id: &str) -> bool {
        self.agents.lock().is_ok_and(|mut a| a.get_mut(agent_id).is_some_and(|s| std::mem::take(&mut s.stop_requested)))
    }

    pub fn is_busy(&self, agent_id: &str) -> bool {
        self.agents.lock().map(|a| a.get(agent_id).is_some_and(|s| s.busy)).unwrap_or(false)
    }

    /// Codex's plan limits. Starts the app server if it isn't running, which stops again when idle.
    pub async fn codex_rate_limits(&self) -> Result<serde_json::Value, String> {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        self.codex.rate_limits(&home).await
    }

    pub async fn list_models(&self, provider: &Provider) -> Result<Vec<crate::providers::ModelOption>, String> {
        match provider {
            Provider::Ollama | Provider::LmStudio => crate::providers::local::models(provider).await,
            Provider::Copilot => crate::providers::opencode::copilot_models().await,
            Provider::Acp => crate::providers::acp_registry::models(&self.db),
            Provider::Cloud(service) => crate::providers::opencode::models(*service).await,
            Provider::Agent(cli) => crate::providers::agent::models(*cli).await,
            Provider::Claude => Ok(crate::providers::claude::models()),
            Provider::Codex => {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
                self.codex.list_models(&home).await
            }
        }
    }

    pub fn stop_acp(&self, agent_id: &str) -> Result<(), String> {
        self.local.stop_familiar(agent_id);
        self.drain_queue(agent_id, &TurnOutcome::Stopped)
    }

    pub async fn settings_changed(&self, agent_id: &str) {
        for codex in self.all_codex() {
            codex.reload_thread(agent_id).await;
        }
    }

    pub fn claude_billing_changed(&self) {
        self.claude.forget_idle(None);
    }

    /// Moves a familiar to the provider in `agent`, saving its other settings with it. Refuses while the
    /// familiar has a turn that would lose its session: in its chat, a side conversation, a room, or a check-in.
    /// Nothing can start one until this returns. A helper keeps going on the provider it started on.
    pub fn switch_provider(&self, agent: &Agent, tools: Option<&crate::link::ToolChanges>) -> Result<(), String> {
        let busy = || format!("{} is busy in a chat, a room or a check-in. Wait for it to finish, or stop it, then change the provider.", agent.name);
        let _background = crate::checkins::claim(&agent.id).ok_or_else(busy)?;
        let agents = self.agents.lock().map_err(|_| "runtime state poisoned")?;
        if agents.get(&agent.id).is_some_and(|s| s.busy) {
            return Err(busy());
        }
        let sides = self.sides.lock().map_err(|_| "runtime state poisoned")?;
        let mine = sides.iter().filter(|(key, _)| crate::side::split(key).0 == agent.id);
        let _idle: Vec<_> = mine.map(|(_, turn)| turn.try_lock().map_err(|_| busy())).collect::<Result<_, _>>()?;
        if let Some(tools) = tools {
            tools.save(&self.db, crate::link::tools::Target::Local { agent, switch: true })?;
        } else if !self.db.switch_provider(agent)? {
            return Err(busy());
        }
        self.reset_session(&agent.id);
        self.claude.forget_idle(Some(&agent.id));
        if let Ok(Some(row)) = self.db.note_switch(agent) {
            self.app.message(&row);
        }
        Ok(())
    }

    pub fn reset_session(&self, agent_id: &str) {
        self.all_codex().iter().for_each(|codex| codex.forget(agent_id));
        self.claude.forget(agent_id);
    }

    pub async fn remove_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        self.stop(agent_id).await?;
        self.reset_session(agent_id);
        // Its side conversations go with it, so stop any turn still running in one.
        for key in crate::side::lanes_of(&self.db, agent_id)? {
            for codex in self.all_codex() {
                let _ = codex.stop(&key).await;
                codex.forget(&key);
            }
            self.claude.forget(&key);
            self.local.stop(&key);
            self.clis.stop(&key);
        }
        if let Ok(mut agents) = self.agents.lock() {
            agents.remove(agent_id);
        }
        Ok(())
    }

    fn update_status(&self, id: i64, status: &str) {
        if let Ok(Some(mut message)) = self.db.message(id) {
            let _ = crate::attachments::attach(&self.db, std::slice::from_mut(&mut message));
            if status == "paused" && keeps_result(message.source.as_deref()) {
                let _ = hold_result(&self.db, id);
            }
            message.status = status.to_string();
            let _ = self.db.update_message(id, &message.text, status);
            self.app.message(&message);
        }
    }

    fn spawn_turn(self: &Arc<Self>, agent_id: String, job: Job) {
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            let outcome = runtime.run_turn(&agent_id, &job).await;
            // A call's job stays open until its reply is heard, so quitting before then still shows it.
            if job.heard.is_none() {
                runtime.end_job(job.message_id);
                crate::notify::turn_ended(&runtime.app, &agent_id, job.source.as_deref(), &outcome);
            }
            crate::telegram::turn_ended(&agent_id, job.message_id, &outcome);
            if let Some(reply) = job.reply {
                let _ = reply.send(outcome.clone());
            }
            runtime.finish_turn(&agent_id);
            let Some(heard) = job.heard else { return };
            // Without a reply, or a phone to read it, the exchange goes in the chat so it isn't lost.
            let done = matches!(outcome, TurnOutcome::Done(_));
            if !done || !matches!(tokio::time::timeout(calls::UNHEARD, heard).await, Ok(Ok(true))) {
                runtime.show_call(&agent_id, job.message_id);
                crate::notify::turn_ended(&runtime.app, &agent_id, job.source.as_deref(), &outcome);
            }
            runtime.end_job(job.message_id);
        });
    }

    fn end_job(&self, message_id: i64) {
        let _ = crate::jobs::end(&self.db, message_id);
        self.jobs_changed();
    }

    /// Puts what was said in a call's message, and the replies to it, in the chat.
    fn show_call(&self, agent_id: &str, message_id: i64) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.remove(&message_id);
        }
        let shown = calls::show(&self.db, message_id).unwrap_or_default();
        // The person may have moved to another chat since.
        let here = self.db.list_messages(agent_id, Some(message_id + 1), 1).is_ok_and(|m| m.iter().any(|m| m.id == message_id));
        if here {
            shown.iter().for_each(|message| self.app.message(message));
        }
    }

    fn finish_turn(self: &Arc<Self>, agent_id: &str) {
        crate::computer::turn_ended(&self.app, agent_id);
        let next = {
            let Ok(mut agents) = self.agents.lock() else { return };
            let Some(state) = agents.get_mut(agent_id) else { return };
            let next = state.queue.pop_front();
            state.busy = next.is_some();
            next
        };
        match next {
            Some(job) => {
                self.update_status(job.message_id, "done");
                let _ = crate::jobs::start(&self.db, job.message_id);
                self.jobs_changed();
                self.spawn_turn(agent_id.to_string(), job);
            }
            None => {
                self.set_busy(agent_id, false);
                self.wake_scheduler();
            }
        }
    }

    /// Brings a result back to a familiar as a message that starts its next turn, when the person is
    /// still in the chat it came from (`home`). Otherwise, or when the turn can't start, it waits in
    /// `home` and reaches the familiar with its next turn.
    pub fn deliver(self: &Arc<Self>, agent_id: &str, home: Option<String>, text: String, source: &str) {
        let still_home = crate::chats::current(&self.db, agent_id).is_ok_and(|now| now == home);
        if still_home && self.send(agent_id, text.clone(), Some(source)).is_ok() {
            return;
        }
        if let Ok(row) = hold(&self.db, agent_id, home.as_deref(), &text, source) {
            if still_home {
                self.app.message(&row);
            }
        }
    }

    /// Runs one exchange in a side conversation: `asker`'s message goes to the familiar whose hidden
    /// chat it is, on that chat's own session, alongside whatever it's doing in its main chat.
    /// `handoff` is the request's row in the handoffs list, moved on as the exchange goes.
    pub async fn side_turn(self: &Arc<Self>, chat_id: &str, handoff: i64, asker: &str, message: &str) -> TurnOutcome {
        let outcome = self.side_exchange(chat_id, handoff, asker, message).await;
        self.move_handoff(handoff, crate::handoffs::Status::of(&outcome));
        outcome
    }

    fn move_handoff(&self, id: i64, status: crate::handoffs::Status) {
        let _ = crate::handoffs::set(&self.db, id, status);
        let _ = self.app.emit(crate::handoffs::CHANGED, ());
    }

    async fn side_exchange(self: &Arc<Self>, chat_id: &str, handoff: i64, asker: &str, message: &str) -> TurnOutcome {
        let Ok(Some(chat)) = crate::side::get(&self.db, chat_id) else {
            return TurnOutcome::Failed("That conversation was deleted.".into());
        };
        let key = crate::side::lane_key(&chat.target_id, &chat.id);
        let lock = match self.sides.lock() {
            Ok(mut sides) => sides.entry(key.clone()).or_default().clone(),
            Err(_) => return TurnOutcome::Failed("runtime state poisoned".into()),
        };
        let _turn = lock.lock().await;
        let sink = SideSink { app: self.app.clone(), chat_id: chat.id.clone() };
        let source = format!("From {asker}");
        let message_id = match self.db.insert_message_in(&chat.id, &chat.target_id, "user", message, "done", Some(&source)) {
            Ok(row) => {
                sink.message(&row);
                row.id
            }
            Err(e) => return TurnOutcome::Failed(e),
        };
        let agent = match self.db.get_agent(&chat.target_id) {
            Ok(Some(agent)) => agent,
            _ => return TurnOutcome::Failed("That familiar no longer exists.".into()),
        };
        // Read again under the lock: the previous exchange may have saved the session.
        let session = crate::side::get(&self.db, &chat.id).ok().flatten().and_then(|c| c.session_id);
        let mut writer = TurnWriter::for_side(&self.db, &sink, &agent, &chat.id, session.clone());
        if let Err(reason) = crate::budgets::check_turn(&self.db, &agent.id) {
            return writer.fail(&reason);
        }
        if let Err(outcome) = gate(&mut writer, &self.db, &agent, crate::remote::quick_setup).await {
            return outcome;
        }
        let framed = if crate::outside::is_app(&chat.asker_id) { crate::outside::framed } else { crate::side::framed };
        let mut prompt = framed(asker, message);
        if session.is_none() && !agent.provider.text_only() {
            if let Ok(Some(earlier)) = crate::providers::local::handover(&self.db, message_id) {
                prompt = format!("{earlier}\n\n{prompt}");
                writer.handover = true;
            }
        }
        let lane = Lane { key, session: lane_session(session, agent.session_id.clone()) };
        let (tx, rx) = mpsc::unbounded_channel();
        let started = match agent.provider {
            Provider::Ollama | Provider::LmStudio | Provider::Copilot | Provider::Acp | Provider::Cloud(_) => crate::providers::local::history(&self.db, message_id)
                .and_then(|history| self.local.start(&self.db, &agent, &lane.key, history, &prompt, tx)),
            Provider::Codex => self.codex_for(&agent).start_turn_in(&agent, Some(&lane), &prompt, &[], tx).await,
            Provider::Claude => self.claude.start_turn_in(&agent, Some(&lane), &prompt, &[], tx).await,
            Provider::Agent(cli) => self.clis.start(cli, &agent, Some(&lane), &prompt, &[], tx),
        };
        match started {
            Ok(()) => {
                self.move_handoff(handoff, crate::handoffs::Status::Accepted);
                let outcome = stream_turn(&mut writer, rx).await;
                if writer.handover {
                    self.claude.forget(&lane.key);
                }
                outcome
            }
            Err(e) => writer.fail_explained(e).await,
        }
    }

    /// Runs a background helper's one turn in its hidden chat (see `helpers`): `task` is shown in the
    /// transcript and `prompt` goes to the CLI, on a fresh session in the familiar's own settings.
    pub async fn helper_turn(self: &Arc<Self>, chat_id: &str, task: &str, prompt: &str, startup: &crate::helpers::Startup) -> TurnOutcome {
        let turn = Hidden { chat_id, shown: task, source: None, prompt, session: LaneSession::Fresh, workspace_only: false, origin: "you" };
        self.hidden_turn(turn, startup).await
    }

    /// Runs one turn in a familiar's hidden chat for a caller that keeps its own record of it: a helper,
    /// a check-in, or a memory review (see `Hidden`).
    pub async fn hidden_turn(self: &Arc<Self>, turn: Hidden<'_>, startup: &crate::helpers::Startup) -> TurnOutcome {
        let Ok(Some(chat)) = crate::side::get(&self.db, turn.chat_id) else {
            return TurnOutcome::Failed("The hidden chat was deleted.".into());
        };
        let agent = match self.db.get_agent(&chat.target_id) {
            Ok(Some(agent)) if turn.workspace_only => crate::checkins::clamped(agent),
            Ok(Some(agent)) => agent,
            _ => return TurnOutcome::Failed("That familiar no longer exists.".into()),
        };
        let sink = SideSink { app: self.app.clone(), chat_id: chat.id.clone() };
        let source = turn.source.map_or_else(|| format!("From {}", agent.name), String::from);
        match self.db.insert_message_in(&chat.id, &agent.id, "user", turn.shown, "done", Some(&source)) {
            Ok(row) => sink.message(&row),
            Err(e) => return TurnOutcome::Failed(e),
        }
        let mut writer = TurnWriter::for_side(&self.db, &sink, &agent, &chat.id, None);
        writer.origin = turn.origin;
        if let Err(reason) = crate::budgets::check_turn(&self.db, &agent.id) {
            return writer.fail(&reason);
        }
        if let Err(outcome) = gate(&mut writer, &self.db, &agent, crate::remote::quick_setup).await {
            return outcome;
        }
        let prompt = turn.prompt;
        let lane = Lane { key: crate::side::lane_key(&agent.id, &chat.id), session: turn.session };
        if !startup.begin() {
            return TurnOutcome::Stopped;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let started = match agent.provider {
            Provider::Ollama | Provider::LmStudio | Provider::Copilot | Provider::Acp | Provider::Cloud(_) => self.local.start(&self.db, &agent, &lane.key, vec![], prompt, tx),
            Provider::Codex => self.codex.start_turn_in(&agent, Some(&lane), prompt, &[], tx).await,
            Provider::Claude => self.claude.start_turn_in(&agent, Some(&lane), prompt, &[], tx).await,
            Provider::Agent(cli) => self.clis.start(cli, &agent, Some(&lane), prompt, &[], tx),
        };
        startup.started();
        match started {
            Ok(()) => stream_turn(&mut writer, rx).await,
            Err(e) => writer.fail_explained(e).await,
        }
    }

    /// Starts `agent`'s turn under `lane` for a caller that keeps its own rows, like a room. Checks the
    /// familiar's Mac first when it runs on another one.
    pub async fn start_lane(&self, agent: &Agent, lane: &Lane, prompt: &str, tx: mpsc::UnboundedSender<ProviderEvent>) -> Result<(), String> {
        crate::remote::ready(&self.db, agent, crate::remote::quick_setup, crate::remote::probe).await?;
        match agent.provider {
            Provider::Ollama | Provider::LmStudio | Provider::Copilot | Provider::Acp | Provider::Cloud(_) => self.local.start(&self.db, agent, &lane.key, vec![], prompt, tx),
            Provider::Codex => self.codex_for(agent).start_turn_in(agent, Some(lane), prompt, &[], tx).await,
            Provider::Claude => self.claude.start_turn_in(agent, Some(lane), prompt, &[], tx).await,
            Provider::Agent(cli) => self.clis.start(cli, agent, Some(lane), prompt, &[], tx),
        }
    }

    /// Interrupts whatever turn runs under a lane key, on any provider.
    /// Covers every Codex app server, since a familiar on another Mac runs its lanes on that Mac's.
    pub async fn stop_lane(&self, key: &str) {
        for codex in self.all_codex() {
            let _ = codex.stop(key).await;
        }
        self.local.stop(key);
        self.clis.stop(key);
        self.claude.stop(key).await;
    }

    /// Lets go of a lane's CLI process or thread once nothing will run in it again.
    pub fn forget_lane(&self, key: &str) {
        for codex in self.all_codex() {
            codex.forget(key);
        }
        self.local.stop(key);
        self.clis.stop(key);
        self.claude.forget(key);
    }

    /// Reloads a familiar's cached tool list when its permissions change.
    async fn sync_tools(&self, agent: &Agent) {
        if agent.host.is_some() || agent.provider.text_only() {
            return;
        }
        let signature = crate::tools::session_signature(&self.db, &agent.id);
        let changed = self
            .agents
            .lock()
            .ok()
            .and_then(|mut agents| agents.entry(agent.id.clone()).or_default().tool_signature.replace(signature.clone()))
            .is_some_and(|old| old != signature);
        if changed {
            self.claude.forget(&agent.id);
            self.codex.reload_thread(&agent.id).await;
        }
    }

    async fn run_turn(self: &Arc<Self>, agent_id: &str, job: &Job) -> TurnOutcome {
        let (message_id, text, source) = (job.message_id, job.text.as_str(), job.source.as_deref());
        let mut agent = match self.db.get_agent(agent_id) {
            Ok(Some(agent)) => agent,
            _ => return TurnOutcome::Failed("That familiar no longer exists.".into()),
        };
        let mut writer = TurnWriter::new(&self.db, &self.app, &agent);
        writer.origin = origin_of(source);
        writer.call = job.heard.as_ref().map(|_| message_id);
        self.take_stop(agent_id);
        if let Err(outcome) = gate(&mut writer, &self.db, &agent, crate::remote::quick_setup).await {
            return outcome;
        }
        // A stop that came while the gate checked the other Mac found no CLI turn to interrupt.
        if self.take_stop(agent_id) {
            return TurnOutcome::Stopped;
        }
        let mut input = match crate::attachments::turn_input(std::path::Path::new(&agent.workspace), text, &job.attachments) {
            Ok(input) => input,
            Err(e) => return writer.fail(&e),
        };
        self.sync_tools(&agent).await;
        let (mut notes, held) = turn_notes(&self.db, &agent);
        if source.is_none() && !text.trim().is_empty() {
            let (target, query) = (agent.clone(), text.chars().take(800).collect::<String>());
            if let Ok(Some(context)) = tokio::task::spawn_blocking(move || crate::memory::turn_context(&target, &query)).await {
                notes.push(context);
            }
        }
        if agent.session_id.is_none() && !agent.provider.text_only() {
            match crate::providers::local::handover(&self.db, message_id) {
                Ok(Some(earlier)) => {
                    notes.insert(0, earlier);
                    writer.handover = true;
                }
                Ok(None) => {}
                Err(e) => return writer.fail(&e),
            }
        }
        let mut lowered = None;
        if writer.call.is_some() {
            let effort = calls::effort(&agent.provider, agent.effort.as_deref());
            lowered = std::mem::replace(&mut agent.effort, effort).filter(|own| agent.effort.as_ref() != Some(own));
            notes.push(calls::NOTE.into());
        } else if let Some(before) = agent.session_id.as_deref().and_then(|id| calls::take_effort(&self.db, id)) {
            agent.effort.get_or_insert(before);
        }
        if !notes.is_empty() {
            input.text = format!("{}\n\n{}", notes.join("\n\n"), input.text);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let started = match agent.provider {
            Provider::Ollama | Provider::LmStudio | Provider::Copilot | Provider::Acp | Provider::Cloud(_) => crate::providers::local::history(&self.db, message_id)
                .and_then(|history| self.local.start(&self.db, &agent, agent_id, history, &input.text, tx)),
            Provider::Codex => self.codex_for(&agent).start_turn(&agent, &input.text, &input.images, tx).await,
            Provider::Claude => self.claude.start_turn(&agent, &input.text, &input.images, tx).await,
            Provider::Agent(cli) => self.clis.start(cli, &agent, None, &input.text, &input.images, tx),
        };
        let outcome = match started {
            Ok(()) => {
                // A stop that came while the turn was starting found nothing to interrupt yet.
                if self.take_stop(agent_id) {
                    match agent.provider {
                        Provider::Ollama | Provider::LmStudio | Provider::Copilot | Provider::Acp | Provider::Cloud(_) => self.local.stop(agent_id),
                        Provider::Codex => drop(self.codex_for(&agent).stop(agent_id).await),
                        Provider::Claude => self.claude.stop(agent_id).await,
                        Provider::Agent(_) => self.clis.stop(agent_id),
                    }
                }
                let outcome = stream_turn(&mut writer, rx).await;
                if writer.handover {
                    // Unanswered, so the next turn starts another session. A live process would keep this one.
                    self.claude.forget(agent_id);
                }
                writer.clear_delivered_notes(&held, &outcome);
                if let (Some(own), Some(session)) = (&lowered, &writer.session) {
                    calls::keep_effort(&self.db, session, own);
                }
                outcome
            }
            Err(e) => writer.fail_explained(e).await,
        };
        if writer.paused {
            self.update_status(message_id, "paused");
            let _ = self.drain_queue(agent_id, &outcome);
        } else if agent.provider.text_only() && matches!(outcome, TurnOutcome::Stopped) {
            self.update_status(message_id, "stopped");
        }
        outcome
    }
}

/// One turn in a familiar's hidden chat, on a session of its own.
pub struct Hidden<'a> {
    pub chat_id: &'a str,
    /// What the transcript shows as the first message, under `source`, or "From <familiar>" when None.
    pub shown: &'a str,
    pub source: Option<&'a str>,
    /// What goes to the CLI.
    pub prompt: &'a str,
    pub session: LaneSession,
    /// Runs with workspace-only access whatever the familiar has, for turns nobody watches.
    pub workspace_only: bool,
    /// Who the usage counts as: "you", "ritual", or "spell".
    pub origin: &'static str,
}

/// Stops a turn before anything spawns when the familiar's Mac can't be reached, with a plain error
/// row in the chat. A familiar saved while its Mac was offline finishes its setup here first.
async fn gate<F, Fut>(writer: &mut TurnWriter<'_>, db: &Db, agent: &Agent, setup: F) -> Result<(), TurnOutcome>
where
    F: FnOnce(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<(), crate::remote::SshError>>,
{
    crate::remote::ready(db, agent, setup, writer.probe).await.map_err(|reason| writer.fail(&reason))
}

/// A side conversation carries on its own session, or starts from a copy of the familiar's main one.
fn lane_session(side: Option<String>, main: Option<String>) -> LaneSession {
    match (side, main) {
        (Some(side), _) => LaneSession::Resume(side),
        (None, Some(main)) => LaneSession::Fork(main),
        (None, None) => LaneSession::Fresh,
    }
}

pub async fn stream_turn(writer: &mut TurnWriter<'_>, mut rx: mpsc::UnboundedReceiver<ProviderEvent>) -> TurnOutcome {
    let mut ui_due: Option<Instant> = None;
    let mut rejected = false;
    loop {
        let event = tokio::select! {
            event = rx.recv() => event,
            _ = sleep_until(ui_due), if ui_due.is_some() => {
                writer.flush_ui();
                ui_due = None;
                continue;
            }
        };
        match event {
            Some(ProviderEvent::Delta(chunk)) => {
                writer.append(&chunk);
                ui_due.get_or_insert_with(|| Instant::now() + UI_FLUSH);
            }
            Some(ProviderEvent::Tool(label)) => writer.tool(&label),
            Some(ProviderEvent::Session(id)) => writer.session(&id),
            Some(ProviderEvent::Model(model)) => writer.model(&model),
            Some(ProviderEvent::Usage { input, output }) => writer.usage = Some((input, output)),
            Some(ProviderEvent::Limits(info)) => {
                rejected = info["status"] == "rejected";
                let snapshot = serde_json::json!({ "info": info, "at": crate::db::now_ms() });
                let _ = writer.db.set_setting(CLAUDE_LIMITS, &snapshot.to_string());
            }
            Some(ProviderEvent::Done) => return writer.close("done"),
            Some(ProviderEvent::Stopped) => return writer.close("stopped"),
            Some(ProviderEvent::Failed(reason)) if rejected => return writer.limit_reached(&reason),
            Some(ProviderEvent::Failed(reason)) => return writer.fail_explained(reason).await,
            None => return writer.fail_explained("The familiar stopped without finishing its reply.".into()).await,
        }
    }
}

async fn sleep_until(due: Option<Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    }
}

struct Segment {
    message: Message,
    unsent: String,
    saved_at: Instant,
}

pub struct TurnWriter<'a> {
    db: &'a Db,
    sink: &'a dyn Sink,
    agent_id: String,
    session: Option<String>,
    /// The turn carries the chat's earlier messages. Its session is saved only once the provider answers,
    /// so a turn that fails before that carries them again.
    pub handover: bool,
    new_session: Option<String>,
    active_model: Option<String>,
    segment: Option<Segment>,
    last_text: String,
    /// Whether the latest row this turn wrote is a reply, not a tool.
    replied: bool,
    /// Whether the provider has said or done anything, which shows it took the message.
    answered: bool,
    paused: bool,
    provider: Provider,
    /// "you", "ritual", or "spell".
    pub origin: &'static str,
    /// The message from a voice call this replies to. The text is then said instead of shown (see `calls`).
    call: Option<i64>,
    usage: Option<(u64, u64)>,
    /// The side conversation this turn writes to, instead of the familiar's current chat.
    chat_id: Option<String>,
    /// The familiar's name and host when it runs on another Mac, to explain an ssh failure plainly.
    remote: Option<(String, String)>,
    /// How a remote familiar's turn checks whether its Mac answers. `remote::probe` outside tests.
    probe: crate::remote::Probe,
}

/// The row a side conversation gets when a turn finishes without a reply after its last tool.
const NO_REPLY: &str = "(no reply)";

/// The settings key for Claude's latest plan limit snapshot.
pub const CLAUDE_LIMITS: &str = "claude_limits";

impl<'a> TurnWriter<'a> {
    pub fn new(db: &'a Db, sink: &'a dyn Sink, agent: &Agent) -> Self {
        TurnWriter {
            db,
            sink,
            agent_id: agent.id.clone(),
            session: agent.session_id.clone(),
            handover: false,
            new_session: None,
            active_model: agent.active_model.clone(),
            segment: None,
            last_text: String::new(),
            replied: false,
            answered: false,
            paused: false,
            provider: agent.provider.clone(),
            origin: "you",
            call: None,
            usage: None,
            chat_id: None,
            remote: agent.host.clone().map(|host| (agent.name.clone(), host)),
            probe: crate::remote::probe,
        }
    }

    /// A writer for a side conversation's turn: its rows and its session stay on that chat.
    pub fn for_side(db: &'a Db, sink: &'a dyn Sink, agent: &Agent, chat_id: &str, session: Option<String>) -> Self {
        TurnWriter { session, chat_id: Some(chat_id.to_string()), ..TurnWriter::new(db, sink, agent) }
    }

    fn insert(&self, role: &str, text: &str, status: &str) -> Result<Message, String> {
        // The phone has to tell this call's reply, what it posts, or its failure from another's.
        let source = self.call.filter(|_| role != "tool").map(|id| id.to_string());
        match &self.chat_id {
            Some(chat) => self.db.insert_message_in(chat, &self.agent_id, role, text, status, source.as_deref()),
            None => self.db.insert_message_from(&self.agent_id, role, text, status, source.as_deref()),
        }
    }

    fn record_usage(&mut self) {
        if let Some((input, output)) = self.usage.take() {
            let _ = self.db.insert_usage(&self.agent_id, &self.provider, self.origin, input, output);
        }
    }

    /// The provider took the turn, so its session has the messages handed over.
    fn answered(&mut self) {
        self.answered = true;
        self.handover = false;
        if let Some(id) = self.new_session.take() {
            self.session(&id);
        }
    }

    fn append(&mut self, chunk: &str) {
        self.answered();
        let segment = match self.segment.as_mut() {
            Some(segment) => segment,
            None => {
                let chunk = chunk.trim_start();
                if chunk.is_empty() {
                    return;
                }
                let Ok(message) = self.insert(if self.call.is_some() { calls::SPOKEN } else { "assistant" }, chunk, "streaming") else {
                    return;
                };
                self.sink.message(&message);
                self.segment = Some(Segment { message, unsent: String::new(), saved_at: Instant::now() });
                return;
            }
        };
        segment.message.text.push_str(chunk);
        segment.unsent.push_str(chunk);
        if segment.saved_at.elapsed() >= DB_FLUSH {
            let _ = self.db.update_message(segment.message.id, &segment.message.text, "streaming");
            segment.saved_at = Instant::now();
        }
    }

    fn flush_ui(&mut self) {
        if let Some(segment) = self.segment.as_mut().filter(|s| !s.unsent.is_empty()) {
            self.sink.delta(&self.agent_id, segment.message.id, &segment.unsent);
            segment.unsent.clear();
        }
    }

    fn end_segment(&mut self, status: &str) {
        if let Some(mut segment) = self.segment.take() {
            segment.message.text.truncate(segment.message.text.trim_end().len());
            let mut post = String::new();
            if self.call.is_some() {
                let (spoken, rest) = calls::split(&segment.message.text);
                post = rest.to_string();
                segment.message.text = spoken.to_string();
            }
            segment.message.status = status.to_string();
            segment.message.updated_at = Some(crate::db::now_ms());
            let _ = self.db.update_message(segment.message.id, &segment.message.text, status);
            self.sink.message(&segment.message);
            self.last_text = segment.message.text;
            self.replied = true;
            if post.is_empty() {
                return;
            }
            if let Ok(message) = self.insert("assistant", &post, status) {
                self.sink.message(&message);
            }
            self.last_text = post;
        }
    }

    fn tool(&mut self, label: &str) {
        self.answered();
        self.end_segment("done");
        self.replied = false;
        // An empty label is a tool that adds its own row, like asking another familiar.
        if label.is_empty() {
            return;
        }
        if let Ok(message) = self.insert("tool", label, "done") {
            self.sink.message(&message);
        }
    }

    fn model(&mut self, model: &str) {
        if self.active_model.as_deref() != Some(model) {
            let _ = self.db.set_active_model(&self.agent_id, model);
            self.active_model = Some(model.to_string());
            self.sink.model(&self.agent_id, model);
        }
    }

    fn session(&mut self, id: &str) {
        if self.handover {
            self.new_session = Some(id.to_string());
            return;
        }
        if self.session.as_deref() != Some(id) {
            let _ = match &self.chat_id {
                Some(chat) => self.db.set_chat_session(chat, id),
                None => self.db.set_session(&self.agent_id, Some(id)),
            };
            self.session = Some(id.to_string());
        }
    }

    fn close(&mut self, status: &str) -> TurnOutcome {
        if status == "done" {
            self.answered();
        }
        self.end_segment(status);
        // A side conversation shows a turn that ended after a tool, or with no text at all, as finished.
        if status == "done" && self.chat_id.is_some() && !self.replied {
            if let Ok(message) = self.insert("assistant", NO_REPLY, "done") {
                self.sink.message(&message);
            }
        }
        self.record_usage();
        if let Some((_, host)) = &self.remote {
            crate::remote::set_offline(host, false);
        }
        if status == "stopped" {
            TurnOutcome::Stopped
        } else {
            TurnOutcome::Done(std::mem::take(&mut self.last_text))
        }
    }

    /// `fail` for a provider's own failure. On another Mac, a lost connection reads as the plain
    /// offline message, not what ssh printed.
    async fn fail_explained(&mut self, reason: String) -> TurnOutcome {
        let reason = match &self.remote {
            Some((name, host)) => crate::remote::explain(name, host, reason, self.probe).await,
            None => reason,
        };
        if self.provider.text_only() {
            self.paused = true;
            return self.fail(&reason);
        }
        let lower = reason.to_ascii_lowercase().replace(['_', '-'], " ");
        let limits = ["usage limit", "rate limit", "quota exceeded", "hit your limit", "too many requests", "http 429"];
        if limits.iter().any(|pattern| lower.contains(pattern)) {
            return self.limit_reached(&reason);
        }
        self.fail(&reason)
    }

    fn clear_delivered_notes(&self, held: &[i64], outcome: &TurnOutcome) {
        let done = matches!(outcome, TurnOutcome::Done(_));
        let delivered = match self.provider {
            // Its CLI starts, signs in and opens the chat during the turn, and any of that can fail.
            Provider::Agent(_) => done || self.answered,
            _ => done || !self.provider.text_only(),
        };
        if !held.is_empty() && !self.paused && delivered {
            clear_notes(self.db, held);
        }
    }

    fn limit_reached(&mut self, reason: &str) -> TurnOutcome {
        self.paused = true;
        self.fail(&format!("Paused. {reason} Retry after the limit resets. Your provider hasn't changed."))
    }

    fn fail(&mut self, reason: &str) -> TurnOutcome {
        self.end_segment(if self.paused { "stopped" } else { "done" });
        self.record_usage();
        let reason = reason.trim().to_string();
        if let Ok(message) = self.insert("error", &reason, "done") {
            self.sink.message(&message);
        }
        TurnOutcome::Failed(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{now_ms, Access};

    #[derive(Default)]
    struct Recorder {
        messages: Mutex<Vec<Message>>,
        deltas: Mutex<Vec<(i64, String)>>,
    }

    impl Sink for Recorder {
        fn message(&self, message: &Message) {
            self.messages.lock().unwrap().push(message.clone());
        }
        fn delta(&self, _agent_id: &str, message_id: i64, chunk: &str) {
            self.deltas.lock().unwrap().push((message_id, chunk.to_string()));
        }
        fn model(&self, _agent_id: &str, _model: &str) {}
    }

    #[test]
    fn tells_who_started_a_turn() {
        assert_eq!(origin_of(None), "you");
        assert_eq!(origin_of(Some(&format!("{RITUAL_SOURCE}Morning summary"))), "ritual");
        assert_eq!(origin_of(Some(&format!("{SPELL_SOURCE}Topic brief"))), "spell");
        assert_eq!(origin_of(Some("Something else")), "you");
    }

    #[tokio::test]
    async fn a_provider_limit_explains_the_pause_and_keeps_the_provider() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let mut writer = TurnWriter::new(&db, &sink, &agent);
        let outcome = writer.fail_explained("Usage limit reached until 2pm".into()).await;
        assert!(matches!(outcome, TurnOutcome::Failed(reason) if reason.starts_with("Paused. ") && reason.contains("2pm")));
        assert!(writer.paused);
        let mut writer = TurnWriter::new(&db, &sink, &agent);
        writer.fail_explained("Context limit reached".into()).await;
        assert!(!writer.paused);
        assert_eq!(db.get_agent(&agent.id).unwrap().unwrap().provider, Provider::Claude);
    }

    #[tokio::test]
    async fn only_rejected_limits_pause_a_generic_failure() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        for status in ["allowed", "rejected"] {
            let (tx, rx) = mpsc::unbounded_channel();
            tx.send(ProviderEvent::Limits(serde_json::json!({"status":status}))).unwrap();
            tx.send(ProviderEvent::Failed("Request denied".into())).unwrap();
            let mut writer = TurnWriter::new(&db, &sink, &agent);
            stream_turn(&mut writer, rx).await;
            assert_eq!(writer.paused, status == "rejected");
        }
    }

    #[test]
    fn local_history_excludes_queued_prompts_and_other_chats() {
        let (db, agent) = setup();
        db.insert_message(&agent.id, "user", "another chat", "done").unwrap();
        crate::chats::start(&db, &agent.id).unwrap();
        db.insert_message(&agent.id, "user", "unavailable", "paused").unwrap();
        db.insert_message(&agent.id, "assistant", "partial", "stopped").unwrap();
        db.insert_message(&agent.id, "user", "earlier", "done").unwrap();
        let second = db.insert_message(&agent.id, "user", "second", "queued").unwrap();
        db.insert_message(&agent.id, "assistant", "first reply", "done").unwrap();
        std::thread::sleep(Duration::from_millis(2));
        // Its turn starts once the first reply is in.
        db.update_message(second.id, "second", "done").unwrap();
        std::thread::sleep(Duration::from_millis(2));
        let current = db.insert_message(&agent.id, "user", "current", "done").unwrap();
        db.insert_message(&agent.id, "user", "future", "queued").unwrap();
        db.insert_message(&agent.id, "assistant", "second reply", "done").unwrap();
        let history = crate::providers::local::history(&db, current.id).unwrap();
        assert_eq!(serde_json::Value::Array(history), serde_json::json!([
            {"role":"user","content":"earlier"}, {"role":"assistant","content":"first reply"},
            {"role":"user","content":"second"}, {"role":"assistant","content":"second reply"}
        ]));
    }

    #[test]
    fn history_keeps_every_part_of_a_reply_with_tools_and_messages_without_one() {
        let (db, agent) = setup();
        for (role, text) in [
            ("user", "The office plant is called Fern"), ("assistant", "Let me note that."), ("tool", "$ ls"), ("assistant", "Noted."),
            ("user", "It's in the kitchen"), ("error", "Connection lost"),
        ] {
            db.insert_message(&agent.id, role, text, "done").unwrap();
        }
        // Still waiting for a turn, which passes it on by itself.
        hold(&db, &agent.id, None, "Tests pass", "Helper tests").unwrap();
        let current = db.insert_message(&agent.id, "user", "What's its name?", "done").unwrap();
        assert_eq!(serde_json::Value::Array(crate::providers::local::history(&db, current.id).unwrap()), serde_json::json!([
            {"role":"user","content":"The office plant is called Fern"}, {"role":"assistant","content":"Let me note that.\n\nNoted."},
            {"role":"user","content":"It's in the kitchen"}
        ]));
        let text = crate::providers::local::handover(&db, current.id).unwrap().unwrap();
        assert!(text.contains("Message to you: The office plant is called Fern\n\nYour reply: Let me note that."), "{text}");
        assert!(!text.contains("What's its name?"), "{text}");
    }

    #[test]
    fn a_handover_is_short_and_keeps_the_latest_messages() {
        let (db, agent) = setup();
        let first = db.insert_message(&agent.id, "user", "very first", "done").unwrap();
        assert_eq!(crate::providers::local::handover(&db, first.id).unwrap(), None, "a new chat has nothing to hand over");
        for n in 0..12 {
            db.insert_message(&agent.id, "assistant", &format!("{} answer {n}", "é".repeat(9000)), "done").unwrap();
            db.insert_message(&agent.id, "user", &format!("question {n}"), "done").unwrap();
        }
        let current = db.insert_message(&agent.id, "user", "now", "done").unwrap();
        let text = crate::providers::local::handover(&db, current.id).unwrap().unwrap();
        assert!(text.chars().count() < 25_000);
        assert!(!text.contains("very first") && text.contains("é answer 11\n") && text.contains("question 11"));
    }

    #[test]
    fn a_text_only_provider_gets_a_cut_version_of_what_came_before_a_switch() {
        let (db, agent) = setup();
        let say = |role: &str, text: &str| {
            std::thread::sleep(Duration::from_millis(2));
            db.insert_message(&agent.id, role, text, "done").unwrap()
        };
        let long = |n: usize| format!("{} {n}", "é".repeat(9000));
        for n in 0..10 {
            say("user", &format!("question {n}"));
            say("assistant", &long(n));
        }
        let size = |id: i64| crate::providers::local::history(&db, id).unwrap().iter().map(|m| m["content"].as_str().unwrap().chars().count()).collect::<Vec<_>>();
        assert!(size(say("user", "before").id).iter().sum::<usize>() > 90_000, "a chat that stays with its provider goes whole");
        std::thread::sleep(Duration::from_millis(2));
        db.switch_provider(&Agent { provider: Provider::Ollama, ..agent.clone() }).unwrap();
        assert!(size(say("user", "now").id).iter().sum::<usize>() <= 24_000);
        say("assistant", "ok");
        say("user", &long(11));
        say("assistant", &long(12));
        let after = size(say("user", "later").id);
        assert_eq!(after[after.len() - 2..], [9003, 9003], "messages from after the switch go whole");
        assert!(after[..after.len() - 2].iter().sum::<usize>() <= 24_010);
    }

    #[test]
    fn messages_from_the_same_millisecond_stay_in_order() {
        let (db, agent) = setup();
        let first = db.insert_message(&agent.id, "user", "first", "done").unwrap();
        let queued = db.insert_message(&agent.id, "user", "second", "done").unwrap();
        let reply = db.insert_message(&agent.id, "assistant", "first reply", "done").unwrap();
        let current = db.insert_message(&agent.id, "user", "current", "done").unwrap();
        // The reply shares its millisecond with its own prompt, with the start of the queued one, then with everything.
        for (asked, waiting, replied, started) in [(5, 6, 5, 9), (1, 2, 5, 5), (5, 5, 5, 5)] {
            for (id, created, updated) in [(first.id, asked, None), (queued.id, waiting, Some(started)), (reply.id, replied, Some(replied))] {
                db.with(|c| c.execute("UPDATE messages SET created_at = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![id, created, updated])).unwrap();
            }
            let said: Vec<_> = crate::providers::local::history(&db, current.id).unwrap().iter().map(|m| m["content"].as_str().unwrap().to_string()).collect();
            assert_eq!(said, ["first", "first reply", "second"], "{asked} {waiting} {replied} {started}");
        }
    }

    #[tokio::test]
    async fn a_handover_goes_again_until_the_provider_answers() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let saved = || db.get_agent(&agent.id).unwrap().unwrap().session_id;
        for (events, session) in [
            (vec![ProviderEvent::Failed("Not signed in".into())], None),
            (vec![ProviderEvent::Stopped], None),
            (vec![ProviderEvent::Delta("Fern".into()), ProviderEvent::Failed("Lost".into())], Some("new")),
        ] {
            let (tx, rx) = mpsc::unbounded_channel();
            tx.send(ProviderEvent::Session("new".into())).unwrap();
            events.into_iter().for_each(|event| tx.send(event).unwrap());
            let mut writer = TurnWriter::new(&db, &sink, &agent);
            writer.handover = true;
            stream_turn(&mut writer, rx).await;
            assert_eq!(saved().as_deref(), session);
        }
    }

    #[tokio::test]
    async fn records_a_turns_usage_once_it_ends() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(ProviderEvent::Usage { input: 10, output: 2 }).unwrap();
        tx.send(ProviderEvent::Usage { input: 30, output: 5 }).unwrap();
        tx.send(ProviderEvent::Done).unwrap();
        let mut writer = TurnWriter::new(&db, &sink, &agent);
        writer.origin = "spell";
        stream_turn(&mut writer, rx).await;
        let rows = db.usage_since(0).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].input, rows[0].output, rows[0].origin.as_str()), (30, 5, "spell"));
    }

    fn setup() -> (Db, Agent) {
        let db = Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "a".into(),
            name: "Ada".into(),
            provider: Provider::Claude,
            model: None,
            workspace: "/tmp".into(),
            access: Access::Workspace,
            session_id: None,
            avatar: crate::db::Avatar::for_seed("a"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        };
        db.insert_agent(&agent).unwrap();
        (db, agent)
    }

    #[tokio::test(start_paused = true)]
    async fn splits_text_around_tools_and_saves_session() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        for event in [
            ProviderEvent::Session("s1".into()),
            ProviderEvent::Model("gpt-6.2-sol".into()),
            ProviderEvent::Delta("Let me ".into()),
            ProviderEvent::Delta("check.".into()),
            ProviderEvent::Tool("$ ls".into()),
            ProviderEvent::Delta("\n\n".into()),
            ProviderEvent::Delta("Found it.\n".into()),
            ProviderEvent::Done,
        ] {
            tx.send(event).unwrap();
        }
        let outcome = stream_turn(&mut TurnWriter::new(&db, &sink, &agent), rx).await;
        assert_eq!(outcome, TurnOutcome::Done("Found it.".into()));

        let saved = db.list_messages("a", None, 10).unwrap();
        let rows: Vec<(&str, &str, &str)> =
            saved.iter().map(|m| (m.role.as_str(), m.text.as_str(), m.status.as_str())).collect();
        assert_eq!(
            rows,
            [("assistant", "Let me check.", "done"), ("tool", "$ ls", "done"), ("assistant", "Found it.", "done")]
        );
        assert_eq!(db.get_agent("a").unwrap().unwrap().session_id.as_deref(), Some("s1"));
        assert_eq!(db.get_agent("a").unwrap().unwrap().active_model.as_deref(), Some("gpt-6.2-sol"));
    }

    #[tokio::test]
    async fn a_call_stays_out_of_the_chat_except_what_the_familiar_posts() {
        let (db, agent) = setup();
        let recorder = Recorder { messages: Mutex::default(), deltas: Mutex::default() };
        let said = db.insert_message_from("a", calls::HEARD, "What do I need for pancakes?", "done", Some("From Pocket")).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        for chunk in ["Three things. ", "I listed them.\n\n[po", "st]\n- Flour\n- Milk\n- Eggs"] {
            tx.send(ProviderEvent::Delta(chunk.into())).unwrap();
        }
        tx.send(ProviderEvent::Done).unwrap();
        let mut writer = TurnWriter::new(&db, &recorder, &agent);
        writer.call = Some(said.id);
        assert_eq!(stream_turn(&mut writer, rx).await, TurnOutcome::Done("- Flour\n- Milk\n- Eggs".into()));

        let rows = |db: &Db| db.list_messages("a", None, 10).unwrap().into_iter().map(|m| (m.role, m.text)).collect::<Vec<_>>();
        assert_eq!(rows(&db), [("assistant".into(), "- Flour\n- Milk\n- Eggs".to_string())]);
        assert!(crate::chats::search(&db, "pancakes", 10).unwrap().is_empty());
        // The phone reads this one aloud.
        let spoken = recorder.messages.lock().unwrap().iter().rfind(|m| m.role == calls::SPOKEN).cloned().unwrap();
        assert_eq!((spoken.text.as_str(), spoken.status.as_str()), ("Three things. I listed them.", "done"));
        assert!(recorder.messages.lock().unwrap().iter().all(|m| m.source == Some(said.id.to_string())), "both parts name what they answer");

        // The familiar still knows what was said.
        let next = db.insert_message("a", "user", "And for waffles?", "done").unwrap();
        let history = crate::providers::local::history(&db, next.id).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!((history[0]["role"].as_str(), history[0]["content"].as_str()), (Some("user"), Some("What do I need for pancakes?")));
        assert_eq!(history[1]["content"], "Three things. I listed them.\n\n- Flour\n- Milk\n- Eggs");

        // Nobody heard the reply, so the exchange shows, once.
        assert_eq!(calls::show(&db, said.id).unwrap().iter().map(|m| m.role.as_str()).collect::<Vec<_>>(), ["user", "assistant"]);
        assert_eq!(rows(&db)[..2], [("user".into(), "What do I need for pancakes?".into()), ("assistant".into(), "Three things. I listed them.".into())]);
        assert_eq!(crate::chats::search(&db, "pancakes", 10).unwrap().len(), 1);
        assert!(calls::show(&db, said.id).unwrap().is_empty() && calls::show(&db, next.id).unwrap().is_empty());
        db.with(|c| c.execute("INSERT INTO messages_fts(messages_fts) VALUES ('integrity-check')", []).map(|_| ())).unwrap();
    }

    #[test]
    fn showing_one_exchange_leaves_other_calls_hidden() {
        let (db, _) = setup();
        // The second call came in before the first one had its reply.
        let [one, two] = ["one", "two"].map(|text| db.insert_message("a", calls::HEARD, text, "done").unwrap().id);
        for (text, prompt) in [("first", one), ("more first", one), ("second", two)] {
            db.insert_message_from("a", calls::SPOKEN, text, "done", Some(&prompt.to_string())).unwrap();
        }
        let shown = |id| calls::show(&db, id).unwrap().into_iter().map(|m| (m.text, m.source)).collect::<Vec<_>>();
        assert_eq!(shown(one), [("one".to_string(), None), ("first".into(), None), ("more first".into(), None)]);
        assert_eq!(db.list_messages("a", None, 10).unwrap().len(), 3);
        assert_eq!(shown(two), [("two".to_string(), None), ("second".into(), None)]);
    }

    #[tokio::test(start_paused = true)]
    async fn side_turns_write_to_their_own_chat() {
        let (db, agent) = setup();
        db.insert_message("a", "user", "Main chat", "done").unwrap();
        db.set_session("a", Some("main-session")).unwrap();
        let other = Agent { id: "b".into(), name: "Bo".into(), ..agent.clone() };
        db.insert_agent(&other).unwrap();
        let side = crate::side::create(&db, "b", "a", "hello").unwrap();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        for event in [
            ProviderEvent::Session("side-session".into()),
            ProviderEvent::Delta("Hi ".into()),
            ProviderEvent::Tool(String::new()),
            ProviderEvent::Tool("$ ls".into()),
            ProviderEvent::Delta("Bo.".into()),
            ProviderEvent::Done,
        ] {
            tx.send(event).unwrap();
        }
        let mut writer = TurnWriter::for_side(&db, &sink, &agent, &side.id, None);
        assert_eq!(stream_turn(&mut writer, rx).await, TurnOutcome::Done("Bo.".into()));

        let rows: Vec<(String, String)> = crate::side::messages(&db, &side.id).unwrap().into_iter().map(|m| (m.role, m.text)).collect();
        assert_eq!(rows, [("assistant".into(), "Hi".into()), ("tool".into(), "$ ls".into()), ("assistant".into(), "Bo.".into())]);
        let main: Vec<String> = db.list_messages("a", None, 10).unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(main, ["Main chat"], "the main chat is untouched");
        assert_eq!(db.get_agent("a").unwrap().unwrap().session_id.as_deref(), Some("main-session"));
        assert_eq!(crate::side::get(&db, &side.id).unwrap().unwrap().session_id.as_deref(), Some("side-session"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_side_turn_that_ends_without_a_reply_says_so() {
        let (db, agent) = setup();
        let side = crate::side::create(&db, "a", "a", "hello").unwrap();
        let sink = Recorder::default();
        let rows = |events: Vec<ProviderEvent>, chat: Option<&str>| {
            let (tx, rx) = mpsc::unbounded_channel();
            for event in events {
                tx.send(event).unwrap();
            }
            let mut writer = match chat {
                Some(chat) => TurnWriter::for_side(&db, &sink, &agent, chat, None),
                None => TurnWriter::new(&db, &sink, &agent),
            };
            async move { stream_turn(&mut writer, rx).await }
        };
        assert_eq!(rows(vec![ProviderEvent::Done], Some(&side.id)).await, TurnOutcome::Done(String::new()));
        assert_eq!(rows(vec![ProviderEvent::Tool("$ ls".into()), ProviderEvent::Done], Some(&side.id)).await, TurnOutcome::Done(String::new()));
        let got: Vec<(String, String, String)> = crate::side::messages(&db, &side.id).unwrap().into_iter().map(|m| (m.role, m.text, m.status)).collect();
        let row = |role: &str, text: &str| (role.to_string(), text.to_string(), "done".to_string());
        assert_eq!(got, [row("assistant", NO_REPLY), row("tool", "$ ls"), row("assistant", NO_REPLY)]);
        rows(vec![ProviderEvent::Done], None).await;
        assert!(db.list_messages("a", None, 10).unwrap().is_empty(), "the main chat gets no placeholder");
    }

    #[tokio::test]
    async fn held_messages_survive_a_limit_and_reach_the_next_turn_once() {
        let (db, agent) = setup();
        assert_eq!(turn_notes(&db, &agent), (vec![], vec![]));
        let row = hold(&db, "a", None, "Scribe replied to your message:\n\nDone.", "Reply from Scribe").unwrap();
        assert_eq!((row.role.as_str(), row.source.as_deref()), ("user", Some("Reply from Scribe")), "the person sees it");
        hold(&db, "a", None, "Helper tests finished.", "Helper tests").unwrap();
        let (notes, held) = turn_notes(&db, &agent);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("Reply from Scribe") && notes[0].ends_with("Done."), "{}", notes[0]);
        assert!(notes[1].ends_with("Helper tests finished."), "{}", notes[1]);
        let sink = Recorder::default();
        let mut blocked = TurnWriter::new(&db, &sink, &agent);
        let outcome = blocked.fail_explained("Usage limit reached".into()).await;
        blocked.clear_delivered_notes(&held, &outcome);
        assert_eq!(turn_notes(&db, &agent).0, notes);
        let mut retry = TurnWriter::new(&db, &sink, &agent);
        let outcome = retry.close("done");
        retry.clear_delivered_notes(&held, &outcome);
        assert_eq!(turn_notes(&db, &agent), (vec![], vec![]));
    }

    #[tokio::test]
    async fn held_messages_wait_until_a_coding_agent_answers() {
        let (db, agent) = setup();
        let agent = Agent { provider: Provider::Agent(crate::db::AgentCli::Grok), ..agent };
        hold(&db, "a", None, "Done.", "Reply from Scribe").unwrap();
        let (notes, held) = turn_notes(&db, &agent);
        let sink = Recorder::default();
        for (events, left) in [
            (vec![ProviderEvent::Failed("Sign in to Grok Build".into())], &notes[..]),
            (vec![ProviderEvent::Session("s".into()), ProviderEvent::Stopped], &notes[..]),
            (vec![ProviderEvent::Delta("Thanks".into()), ProviderEvent::Stopped], &[]),
        ] {
            let (tx, rx) = mpsc::unbounded_channel();
            events.into_iter().for_each(|event| tx.send(event).unwrap());
            let mut writer = TurnWriter::new(&db, &sink, &agent);
            let outcome = stream_turn(&mut writer, rx).await;
            writer.clear_delivered_notes(&held, &outcome);
            assert_eq!(turn_notes(&db, &agent).0, left);
        }
    }

    #[test]
    fn paused_deliveries_wait_without_duplicating_the_chat_row() {
        let (db, agent) = setup();
        let row = db.insert_message_from(&agent.id, "user", "Result", "paused", Some("Helper tests")).unwrap();
        hold_result(&db, row.id).unwrap();
        let (notes, ids) = turn_notes(&db, &agent);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].ends_with("Result"));
        assert_eq!(db.list_messages(&agent.id, None, 10).unwrap().len(), 1);
        clear_notes(&db, &ids);
        assert!(turn_notes(&db, &agent).0.is_empty());
    }

    #[test]
    fn held_messages_wait_for_their_own_chat() {
        let (db, agent) = setup();
        let first = crate::chats::start(&db, "a").unwrap().id;
        hold(&db, "a", Some(&first), "Reply for the first chat.", "Reply from Scribe").unwrap();
        let second = crate::chats::start(&db, "a").unwrap().id;
        assert!(turn_notes(&db, &agent).0.is_empty(), "a turn in another chat doesn't take it");
        crate::chats::open(&db, "a", &first).unwrap();
        assert_eq!(turn_notes(&db, &agent).0.len(), 1, "it waits for the first chat");
        // A deleted home chat sends it to the current chat instead of losing it.
        crate::chats::open(&db, "a", &second).unwrap();
        crate::chats::delete(&db, &first).unwrap();
        hold(&db, "a", Some(&first), "Reply after the chat was deleted.", "Reply from Scribe").unwrap();
        let notes = turn_notes(&db, &agent).0;
        assert!(notes.len() == 1 && notes[0].ends_with("Reply after the chat was deleted."), "{notes:?}");
    }

    #[test]
    fn side_conversations_fork_the_main_session_once() {
        assert_eq!(lane_session(None, Some("m".into())), LaneSession::Fork("m".into()));
        assert_eq!(lane_session(Some("s".into()), Some("m".into())), LaneSession::Resume("s".into()));
        assert_eq!(lane_session(None, None), LaneSession::Fresh);
    }

    #[tokio::test(start_paused = true)]
    async fn batches_deltas_for_the_ui() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        let feeder = tokio::spawn(async move {
            tx.send(ProviderEvent::Delta("a".into())).unwrap();
            for chunk in ["b", "c", "d"] {
                tx.send(ProviderEvent::Delta(chunk.into())).unwrap();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            tx.send(ProviderEvent::Delta("e".into())).unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            tx.send(ProviderEvent::Done).unwrap();
        });
        stream_turn(&mut TurnWriter::new(&db, &sink, &agent), rx).await;
        feeder.await.unwrap();
        let chunks: Vec<String> = sink.deltas.lock().unwrap().iter().map(|(_, c)| c.clone()).collect();
        assert_eq!(chunks, ["bcd", "e"]);
        assert_eq!(db.list_messages("a", None, 1).unwrap()[0].text, "abcde");
    }

    async fn live_turn(provider: Provider, prompt: &str) -> (Db, Vec<Message>) {
        let workspace = std::env::temp_dir().join(format!("grimoire-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&workspace).unwrap();
        let db = Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "live".into(),
            name: "Live".into(),
            provider: provider.clone(),
            model: None,
            workspace: workspace.to_string_lossy().into_owned(),
            access: Access::Workspace,
            session_id: None,
            avatar: crate::db::Avatar::for_seed("a"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        };
        db.insert_agent(&agent).unwrap();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        let codex = Arc::new(Codex::default());
        let claude = Claude::default();
        match provider {
            Provider::Codex => codex.start_turn(&agent, prompt, &[], tx).await.unwrap(),
            Provider::Claude => claude.start_turn(&agent, prompt, &[], tx).await.unwrap(),
            _ => unreachable!("live CLI test"),
        }
        stream_turn(&mut TurnWriter::new(&db, &sink, &agent), rx).await;
        claude.forget("live");
        let messages = db.list_messages("live", None, 50).unwrap();
        assert!(workspace.join("notes.md").exists(), "agent did not write notes.md: {messages:#?}");
        std::fs::remove_dir_all(workspace).unwrap();
        (db, messages)
    }

    const LIVE_PROMPT: &str = "Create a file named notes.md containing the line `- [ ] test`. Then reply with the single word done.";

    fn assert_live(db: &Db, messages: &[Message]) {
        let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
        assert!(roles.contains(&"tool"), "no tool rows: {messages:#?}");
        assert!(!roles.contains(&"error"), "turn failed: {messages:#?}");
        let last = messages.iter().rev().find(|m| m.role == "assistant").expect("no reply");
        assert_eq!(last.status, "done");
        assert!(last.text.to_lowercase().contains("done"), "unexpected reply: {}", last.text);
        assert!(db.get_agent("live").unwrap().unwrap().session_id.is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "runs the real codex CLI"]
    async fn live_codex_turn() {
        let (db, messages) = live_turn(Provider::Codex, LIVE_PROMPT).await;
        assert_live(&db, &messages);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "runs the real claude CLI"]
    async fn live_claude_turn() {
        let (db, messages) = live_turn(Provider::Claude, LIVE_PROMPT).await;
        assert_live(&db, &messages);
    }

    /// Sends a PNG with the word MARMALADE on it and returns the reply.
    async fn live_image_reply(provider: Provider, model: &str) -> String {
        let workspace = std::env::temp_dir().join(format!("grimoire-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&workspace).unwrap();
        let image = workspace.join("word.png");
        std::fs::write(&image, include_bytes!("testdata/word.png")).unwrap();
        let db = Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "live".into(),
            name: "Live".into(),
            provider: provider.clone(),
            model: Some(model.into()),
            workspace: workspace.to_string_lossy().into_owned(),
            access: Access::Workspace,
            session_id: None,
            avatar: crate::db::Avatar::for_seed("a"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        };
        db.insert_agent(&agent).unwrap();
        let (codex, claude) = (Arc::new(Codex::default()), Claude::default());
        let (tx, rx) = mpsc::unbounded_channel();
        let prompt = "Without using any tools, what word is written in the attached image? Reply with just the word.";
        match provider {
            Provider::Codex => codex.start_turn(&agent, prompt, &[image], tx).await.unwrap(),
            Provider::Claude => claude.start_turn(&agent, prompt, &[image], tx).await.unwrap(),
            _ => unreachable!("live CLI test"),
        }
        let outcome = stream_turn(&mut TurnWriter::new(&db, &Recorder::default(), &agent), rx).await;
        claude.forget("live");
        let tools: Vec<String> = db.list_messages("live", None, 50).unwrap().into_iter().filter(|m| m.role == "tool").map(|m| m.text).collect();
        assert!(tools.is_empty(), "the model used tools instead of the image block: {tools:?}");
        std::fs::remove_dir_all(workspace).unwrap();
        match outcome {
            TurnOutcome::Done(text) => {
                eprintln!("{provider:?} replied: {text}");
                text
            }
            other => panic!("turn did not finish: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "runs the real codex CLI"]
    async fn live_codex_sees_an_image() {
        let reply = live_image_reply(Provider::Codex, "gpt-6.2-sol").await;
        assert!(reply.to_uppercase().contains("MARMALADE"), "unexpected reply: {reply}");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "runs the real claude CLI"]
    async fn live_claude_sees_an_image() {
        let reply = live_image_reply(Provider::Claude, "haiku").await;
        assert!(reply.to_uppercase().contains("MARMALADE"), "unexpected reply: {reply}");
    }

    #[tokio::test(start_paused = true)]
    async fn records_failures_and_closed_channels() {
        let (db, agent) = setup();
        let sink = Recorder::default();
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(ProviderEvent::Delta("partial".into())).unwrap();
        drop(tx);
        stream_turn(&mut TurnWriter::new(&db, &sink, &agent), rx).await;
        let saved = db.list_messages("a", None, 10).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!((saved[0].text.as_str(), saved[0].status.as_str()), ("partial", "done"));
        assert_eq!(saved[1].role, "error");
    }

    #[tokio::test]
    async fn a_turn_for_an_offline_familiar_says_so_plainly() {
        let (db, local) = setup();
        let agent = Agent { id: "r".into(), host: Some("gate-test.local".into()), workspace: "~/w".into(), ..local };
        db.insert_agent(&agent).unwrap();
        db.set_setup_pending("r", true).unwrap();
        let sink = Recorder::default();
        let mut writer = TurnWriter::new(&db, &sink, &agent);
        let gated = gate(&mut writer, &db, &agent, |_, _| async { Err(crate::remote::SshError::Offline) }).await;
        let expected = "Ada runs on gate-test.local, and that computer is offline. Grimoire will finish setting it up when it connects.";
        assert_eq!(gated, Err(TurnOutcome::Failed(expected.into())), "the turn stops before anything spawns");
        let rows: Vec<(String, String)> = db.list_messages("r", None, 10).unwrap().into_iter().map(|m| (m.role, m.text)).collect();
        assert_eq!(rows, [("error".to_string(), expected.to_string())]);
        assert_eq!(sink.messages.lock().unwrap().len(), 1, "the chat shows it");

        // ssh failing once the CLI starts is explained the same way, without the raw ssh line.
        crate::remote::set_offline("gate-test.local", false);
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(ProviderEvent::Failed("ssh: connect to host gate-test.local port 22: Operation timed out".into())).unwrap();
        let outcome = stream_turn(&mut TurnWriter::new(&db, &sink, &agent), rx).await;
        let later = "Ada runs on gate-test.local, and that computer is offline. Try again when it's back.";
        assert_eq!(outcome, TurnOutcome::Failed(later.into()));
        assert!(crate::remote::is_offline("gate-test.local"));

        fn down(_: String) -> crate::remote::ProbeFuture {
            Box::pin(async { Err(crate::remote::SshError::Offline) })
        }
        // A familiar that's set up, on a Mac that went offline since its last turn, gets checked first.
        db.set_setup_pending("r", false).unwrap();
        let set_up = Agent { id: "s".into(), host: Some("first-turn-test.local".into()), ..agent.clone() };
        db.insert_agent(&set_up).unwrap();
        let mut writer = TurnWriter::new(&db, &sink, &set_up);
        writer.probe = down;
        let first = "Ada runs on first-turn-test.local, and that computer is offline. Try again when it's back.";
        let no_setup = |_, _| async { panic!("only a pending familiar runs setup") };
        assert_eq!(gate(&mut writer, &db, &set_up, no_setup).await, Err(TurnOutcome::Failed(first.into())));

        // A CLI that ends without a word from ssh gets the Mac checked, and a lost Mac says so.
        crate::remote::set_offline("first-turn-test.local", false);
        for event in [Some(ProviderEvent::Failed("claude stopped unexpectedly.".into())), None] {
            let (tx, rx) = mpsc::unbounded_channel();
            if let Some(event) = event {
                tx.send(event).unwrap();
            }
            drop(tx);
            let mut writer = TurnWriter::new(&db, &sink, &set_up);
            writer.probe = down;
            assert_eq!(stream_turn(&mut writer, rx).await, TurnOutcome::Failed(first.into()));
        }

        // A local familiar's turn never waits on ssh.
        let mut writer = TurnWriter::new(&db, &sink, &setup().1);
        assert_eq!(gate(&mut writer, &db, &setup().1, |_, _| async { Err(crate::remote::SshError::Offline) }).await, Ok(()));
    }
}
