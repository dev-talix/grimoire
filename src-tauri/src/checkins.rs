//! Check-ins: a familiar wakes on a schedule, looks over its ledger, open questions, recent rituals,
//! and today's drafts, and bothers the person only when something needs them. Off by default per
//! familiar. The ritual scheduler's timer runs them (`due`), so there is one clock for both.
//!
//! Each check-in is one turn in a hidden chat on a fresh session, with the familiar's model and
//! workspace-only access whatever access it has, so an unattended run can't run arbitrary shell
//! commands. Inside it only the Grimoire tools in `ALLOWED` work. A reply of exactly NOTHING, with no
//! question asked and no draft made, leaves no trace: the hidden chat is deleted and nothing is
//! notified. Anything else stays as an entry the person can open from the familiar's settings.
//!
//! An opt-in review runs on a copy of the chat after a pause, 20 turns or a new chat.
//! It returns proposed private notes and skills for Grimoire to validate.
//!
//! `search_chats` also lives here: a familiar searches its own past chats and the rooms it was in.

use crate::db::{now_ms, Access, Agent, Db, Provider};
use crate::helpers::{self, Ending, Startup};
use crate::providers::LaneSession;
use crate::runtime::{Hidden, Runtime};
use crate::{side, AppState};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Notify;

pub const CHANGED: &str = "checkins_changed";
/// The shortest gap between check-ins, in minutes.
pub const MIN_EVERY: u32 = 15;
const MAX_EVERY: u32 = 24 * 60;
/// How long one check-in or memory review may run.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The whole reply of a check-in that found nothing for the person.
pub const NOTHING: &str = "NOTHING";
/// How many messages the person must have sent in a chat since its last review before it gets one.
pub const REVIEW_AFTER: i64 = 4;
/// How long a chat must stay quiet before an automatic memory review runs (with at least `REVIEW_AFTER` new human messages).
pub const REVIEW_IDLE_MS: i64 = 15 * 60_000;
/// How many completed user turns since the last review trigger an automatic review without waiting for inactivity.
pub const REVIEW_TURNS: usize = 20;
/// How long the scheduler waits before rechecking a due review skipped while the familiar was busy.
pub(crate) const BUSY_RECHECK_MS: i64 = 30_000;
/// How long a review waits before retrying after a budget, plan limit guard, or tools-off defer.
pub const REVIEW_DEFER_MS: i64 = 5 * 60_000;
/// Backoff delays after failed memory reviews: 5 min, 15 min, 30 min, 60 min.
const REVIEW_RETRY_BACKOFF_MS: [i64; 4] = [5 * 60_000, 15 * 60_000, 30 * 60_000, 60 * 60_000];
/// Maximum consecutive failed review attempts for the same `through_id` before waiting for new activity or a chat switch.
pub const MAX_REVIEW_FAILURES: i64 = 5;
pub const SEARCH_TOOL: &str = "search_chats";
const SEARCH_MAX: i64 = 20;
/// A room message for `search_chats`: id, room title, kind, author id and name, text, and time.
type RoomRow = (i64, String, String, Option<String>, Option<String>, String, i64);
/// How many room messages `search_chats` reads at a time.
const ROOM_PAGE: i64 = 500;
const KIND_CHECKIN: &str = "checkin";
const KIND_REVIEW: &str = "review";
/// The source label on the first message of a check-in's transcript.
const CHECKIN_SOURCE: &str = "Check-in";
const REVIEW_SOURCE: &str = "Memory review";
/// The only Grimoire tools a check-in can call.
const ALLOWED: [&str; 9] =
    ["read_ledger", "update_ledger", "ask_person", "draft_message", "read_memory", "remember", "forget_memory", "search_chats", "list_familiars"];
/// The tools that put something in front of the person, so a run that used one is kept even when its
/// reply is NOTHING.
const SURFACING: [&str; 2] = ["ask_person", "draft_message"];

/// Schema version 30: check-in settings per familiar, the check-ins and reviews that ran, and how far
/// each chat has been reviewed.
pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "BEGIN;
         CREATE TABLE checkins (
           agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
           settings TEXT NOT NULL,
           next_run_at INTEGER,
           last_run_at INTEGER,
           last_note TEXT
         );
         CREATE TABLE checkin_runs (
           id TEXT PRIMARY KEY,
           agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
           chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
           kind TEXT NOT NULL,
           status TEXT NOT NULL,
           summary TEXT,
           started_at INTEGER NOT NULL,
           finished_at INTEGER
         );
         CREATE INDEX checkin_runs_by_agent ON checkin_runs(agent_id, started_at);
         CREATE TABLE chat_reviews (
           chat_id TEXT PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
           through_id INTEGER NOT NULL
         );
         PRAGMA user_version = 30;
         COMMIT;",
    )
}

/// Additive review scheduling and retry state, safe to run on every launch without a schema bump.
pub(crate) fn ensure(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_review_state (
           chat_id TEXT PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
           pending_through_id INTEGER,
           failures INTEGER NOT NULL DEFAULT 0,
           failed_through_id INTEGER NOT NULL DEFAULT 0,
           retry_after INTEGER,
           deferred_until INTEGER,
           last_error TEXT,
           updated_at INTEGER NOT NULL
         );",
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub every_minutes: u32,
    /// "HH:MM". When `end` is earlier than `start` the hours run past midnight; when they're equal, all day.
    pub start: String,
    pub end: String,
    /// 1 (Monday) to 7 (Sunday), for the day the hours start on. Empty means every day.
    pub days: Vec<u8>,
    /// Review the chat the person leaves for things to remember.
    #[serde(default)]
    pub review_chats: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, every_minutes: 60, start: "09:00".into(), end: "18:00".into(), days: vec![1, 2, 3, 4, 5], review_chats: false }
    }
}

fn parse_time(time: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(time, "%H:%M").map_err(|_| format!("Use a 24-hour time like 09:30, not {time}."))
}

impl Settings {
    /// Checks the settings and returns them tidied.
    pub fn checked(mut self) -> Result<Self, String> {
        if !(MIN_EVERY..=MAX_EVERY).contains(&self.every_minutes) {
            return Err(format!("Check in every {MIN_EVERY} minutes to 24 hours."));
        }
        parse_time(&self.start)?;
        parse_time(&self.end)?;
        if self.days.iter().any(|d| !(1..=7).contains(d)) {
            return Err("Days run from 1 (Monday) to 7 (Sunday).".into());
        }
        self.days.sort_unstable();
        self.days.dedup();
        Ok(self)
    }
}

/// The hours that start on `date`, as (open, close, whether close itself is inside).
fn window<Tz: TimeZone>(s: &Settings, date: NaiveDate, tz: &Tz) -> Option<(DateTime<Tz>, DateTime<Tz>, bool)> {
    if !s.days.is_empty() && !s.days.contains(&(date.weekday().number_from_monday() as u8)) {
        return None;
    }
    let (start, end) = (parse_time(&s.start).ok()?, parse_time(&s.end).ok()?);
    let open = tz.from_local_datetime(&date.and_time(start)).earliest()?;
    let close_date = if end > start { date } else { date + ChronoDuration::days(1) };
    let close = tz.from_local_datetime(&close_date.and_time(end)).earliest()?;
    // All day ends where the next day begins, so that moment isn't counted twice.
    Some((open, close, start != end))
}

/// The next check-in after `after`: the start of the hours, then every `every_minutes` until they end.
pub fn next_run<Tz: TimeZone>(s: &Settings, after: &DateTime<Tz>) -> Option<DateTime<Tz>> {
    let every = i64::from(s.every_minutes.max(MIN_EVERY)) * 60;
    let tz = after.timezone();
    // Yesterday's hours may run past midnight into today.
    (-1..=8).find_map(|offset| {
        let (open, close, inclusive) = window(s, after.date_naive() + ChronoDuration::days(offset), &tz)?;
        let at = if *after < open { open } else {
            let steps = (after.clone() - open.clone()).num_seconds() / every + 1;
            open + ChronoDuration::seconds(steps * every)
        };
        let inside = if inclusive { at <= close } else { at < close };
        inside.then_some(at)
    })
}

/// Whether `now` falls inside the check-in hours.
pub fn in_window<Tz: TimeZone>(s: &Settings, now: &DateTime<Tz>) -> bool {
    let tz = now.timezone();
    (-1..=0).any(|offset| {
        window(s, now.date_naive() + ChronoDuration::days(offset), &tz)
            .is_some_and(|(open, close, inclusive)| *now >= open && if inclusive { *now <= close } else { *now < close })
    })
}

fn next_run_ms(s: &Settings, after_ms: i64) -> Option<i64> {
    let after = Local.timestamp_millis_opt(after_ms).single()?;
    next_run(s, &after).map(|t| t.timestamp_millis())
}

/// A familiar's check-in settings, with when the next one runs and how the last one went.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(flatten)]
    pub settings: Settings,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    /// "Nothing needed you.", "Skipped: …", and the like.
    pub last_note: Option<String>,
}

/// A `checkins` row: the settings as JSON, the next and last run, and the last note.
type Row = (String, Option<i64>, Option<i64>, Option<String>);

pub fn get(db: &Db, agent_id: &str) -> Result<Status, String> {
    let row: Option<Row> = db.with(|c| {
        c.query_row("SELECT settings, next_run_at, last_run_at, last_note FROM checkins WHERE agent_id = ?1", params![agent_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
    })?;
    Ok(match row {
        Some((settings, next_run_at, last_run_at, last_note)) => {
            Status { settings: serde_json::from_str(&settings).unwrap_or_default(), next_run_at, last_run_at, last_note }
        }
        None => Status { settings: Settings::default(), next_run_at: None, last_run_at: None, last_note: None },
    })
}

/// Saves a familiar's settings and works out its next check-in. Saving never runs one.
pub fn save(db: &Db, agent_id: &str, settings: Settings, now: i64) -> Result<Status, String> {
    let agent = db.get_agent(agent_id)?.ok_or("That familiar no longer exists.")?;
    if (settings.enabled || settings.review_chats) && !agent.provider.codex_or_claude() {
        return Err("Check-ins and chat reviews need a Claude or Codex familiar.".into());
    }
    let settings = settings.checked()?;
    let mut current = get(db, agent_id)?;
    current.settings.review_chats = settings.review_chats;
    let next = if !settings.enabled {
        None
    } else if current.settings == settings && current.next_run_at.is_some() {
        current.next_run_at
    } else {
        next_run_ms(&settings, now)
    };
    let text = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
    db.with(|c| {
        c.execute(
            "INSERT INTO checkins (agent_id, settings, next_run_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(agent_id) DO UPDATE SET settings = ?2, next_run_at = ?3",
            params![agent_id, text, next],
        )
    })?;
    get(db, agent_id)
}

fn note(db: &Db, agent_id: &str, text: &str) {
    let _ = db.with(|c| c.execute("UPDATE checkins SET last_note = ?2 WHERE agent_id = ?1", params![agent_id, text]));
}

/// How late the timer may wake for a check-in and still run it, even after the hours end: the last
/// check-in is due right at the end, and the timer always wakes a little after.
const LATE_MS: i64 = 5 * 60_000;

/// Moves every due check-in on and returns the familiars whose check-in runs now, and when the next
/// one is due. A check-in missed while Grimoire was closed runs once, if it's still within the hours.
pub fn due(db: &Db, now: i64) -> Result<(Vec<String>, Option<i64>), String> {
    let rows: Vec<(String, String, Option<i64>)> = db.with(|c| {
        let mut stmt = c.prepare_cached("SELECT agent_id, settings, next_run_at FROM checkins")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    })?;
    let local = Local.timestamp_millis_opt(now).single().ok_or("The clock is out of range.")?;
    let (mut run, mut soonest) = (Vec::new(), None::<i64>);
    for (agent_id, settings, next) in rows {
        let Ok(settings) = serde_json::from_str::<Settings>(&settings) else { continue };
        if !settings.enabled {
            continue;
        }
        let next = match next {
            Some(at) if at > now => at,
            due => {
                if due.is_some_and(|at| now - at <= LATE_MS || in_window(&settings, &local)) {
                    run.push(agent_id.clone());
                }
                let next = next_run_ms(&settings, now);
                db.with(|c| c.execute("UPDATE checkins SET next_run_at = ?2 WHERE agent_id = ?1", params![agent_id, next]))?;
                match next {
                    Some(at) => at,
                    None => continue,
                }
            }
        };
        soonest = Some(soonest.map_or(next, |s| s.min(next)));
    }
    Ok((run, soonest))
}

/// The familiar with workspace-only access, for a turn nobody watches.
pub fn clamped(agent: Agent) -> Agent {
    Agent { access: Access::Workspace, ..agent }
}

/// Whether a check-in's reply says nothing needs the person.
pub fn is_nothing(reply: &str) -> bool {
    reply.trim_matches(|c: char| c.is_whitespace() || "*_`.\"'!".contains(c)).eq_ignore_ascii_case(NOTHING)
}

/// Familiars with a check-in running, so a slow one never overlaps the next.
static RUNNING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
/// Hidden chats where a check-in or review is running.
static LANES: LazyLock<Mutex<HashMap<String, Watch>>> = LazyLock::new(Default::default);

/// What a running check-in or review may do, and the surfacing tools it has used.
#[derive(Default)]
struct Watch {
    review: bool,
    used: Vec<String>,
}

fn lanes() -> std::sync::MutexGuard<'static, HashMap<String, Watch>> {
    LANES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the lane key or tool caller `key` is a running check-in or memory review, which the
/// providers run with no shell approvals and no MCP servers but Grimoire's.
pub fn unattended(key: &str) -> bool {
    side::split(key).1.is_some_and(|chat| lanes().contains_key(chat))
}

/// Whether the lane key or tool caller `key` is a running memory review, which must fork its prior
/// chat session rather than falling back to a fresh empty thread.
pub fn is_review(key: &str) -> bool {
    side::split(key).1.is_some_and(|chat| lanes().get(chat).is_some_and(|w| w.review))
}

/// Held while a check-in or review runs.
pub struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Reserve the background slot if it is free.
pub fn claim(agent_id: &str) -> Option<Claim> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).insert(agent_id.to_string()).then(|| Claim(agent_id.to_string()))
}

/// Refuses a tool a check-in or memory review isn't allowed, when the call comes from its hidden chat
/// (`lane`), and notes the tools that put something in front of the person.
pub fn check_lane(lane: Option<&str>, tool: &str) -> Result<(), String> {
    let Some(chat) = lane else { return Ok(()) };
    let mut lanes = lanes();
    let Some(watch) = lanes.get_mut(chat) else { return Ok(()) };
    if watch.review {
        return Err(format!("A memory review can't use {tool}. Return proposed changes in JSON."));
    }
    if !ALLOWED.contains(&tool) {
        return Err(format!(
            "A check-in can't use {tool}. Ask the person with ask_person, draft with draft_message, or keep a note with update_ledger or remember."
        ));
    }
    if SURFACING.contains(&tool) {
        watch.used.push(tool.to_string());
    }
    Ok(())
}

/// Whether the familiar is replying in a room right now.
fn in_room_turn(db: &Db, agent_id: &str) -> bool {
    db.with(|c| c.query_row("SELECT EXISTS(SELECT 1 FROM room_members WHERE agent_id = ?1 AND speaking = 1)", params![agent_id], |r| r.get(0)))
        .unwrap_or(false)
}

/// Why a familiar's check-in skips this run, if it does. `codex` is a fresh Codex plan reading.
pub fn skip_reason(db: &Db, agent: &Agent, busy: bool, tools_on: bool, codex: Option<&Value>, now: i64) -> Option<String> {
    if agent.host.is_some() {
        return Some(format!("{} runs on another Mac, where Grimoire's tools don't reach yet.", agent.name));
    }
    // Its settings stay when the familiar switches to another provider.
    if !agent.provider.codex_or_claude() {
        return Some("Check-ins need a Claude or Codex familiar.".into());
    }
    if !tools_on {
        return Some("Grimoire's tools are off, so a check-in couldn't act.".into());
    }
    if busy {
        return Some(format!("{} was in the middle of a turn.", agent.name));
    }
    if let Err(reason) = crate::budgets::check_turn(db, &agent.id) {
        return Some(reason);
    }
    crate::budgets::provider_pause(db, &agent.provider, codex, now).map(|reason| format!("Check-ins are paused. {reason}"))
}

/// Why a chat review skips right now, if it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewSkip {
    /// Reviews are off, or this familiar doesn't run on a local tool provider.
    Ineligible(String),
    /// The familiar is currently busy in a chat or room turn; retry once idle.
    Busy(String),
    /// Tools are off, token budget is used up, or plan guard is active; defer for `REVIEW_DEFER_MS`.
    Deferred(String),
}

/// Why a familiar's memory review skips right now, if it does. `codex` is a fresh Codex plan reading.
pub fn review_skip_reason(db: &Db, agent: &Agent, busy: bool, tools_on: bool, codex: Option<&Value>, now: i64) -> Option<ReviewSkip> {
    if !get(db, &agent.id).is_ok_and(|s| s.settings.review_chats) {
        return Some(ReviewSkip::Ineligible(format!("Chat reviews are off for {}.", agent.name)));
    }
    if agent.host.is_some() {
        return Some(ReviewSkip::Ineligible(format!(
            "{} runs on another Mac, where Grimoire's tools don't reach yet.",
            agent.name
        )));
    }
    if !agent.provider.codex_or_claude() {
        return Some(ReviewSkip::Ineligible("Chat reviews need a Claude or Codex familiar.".into()));
    }
    if !tools_on {
        return Some(ReviewSkip::Deferred("Grimoire's tools are off, so a chat review couldn't run.".into()));
    }
    if busy {
        return Some(ReviewSkip::Busy(format!("{} was in the middle of a turn.", agent.name)));
    }
    if let Err(reason) = crate::budgets::check_turn(db, &agent.id) {
        return Some(ReviewSkip::Deferred(reason));
    }
    crate::budgets::provider_pause(db, &agent.provider, codex, now)
        .map(|reason| ReviewSkip::Deferred(format!("Chat reviews are paused. {reason}")))
}

fn eligible_for_review(db: &Db, agent: &Agent) -> bool {
    agent.host.is_none() && agent.provider.codex_or_claude() && get(db, &agent.id).is_ok_and(|s| s.settings.review_chats)
}

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", flat[..at].trim_end()),
        None => flat,
    }
}

fn clock(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%a %-d %b %H:%M").to_string()).unwrap_or_default()
}

/// What a check-in tells the familiar: the time, its ledger, its open questions, the rituals that ran
/// since `since`, and today's drafts, then what to do.
pub fn prompt(db: &Db, agent: &Agent, now: DateTime<Local>, since: i64) -> String {
    let mut text = format!(
        "(Grimoire: this is a scheduled check-in. Nobody is watching it. It's {}.)\n\nLook over what you're keeping track of for the person and decide whether anything needs them now.",
        now.format("%A %-d %B %Y, %H:%M")
    );
    let ledger = crate::ledger::call_tool(db, &agent.id, "read_ledger", &json!({})).unwrap_or_default();
    text.push_str(&format!("\n\nYour ledger:\n{ledger}"));

    let questions: Vec<String> = crate::inbox::open_questions(db)
        .unwrap_or_default()
        .into_iter()
        .filter(|q| q.agent_id == agent.id)
        .map(|q| format!("- {} (asked {})", q.title, q.created_at.map(clock).unwrap_or_default()))
        .collect();
    text.push_str("\n\nYour open questions in the person's inbox:\n");
    text.push_str(&if questions.is_empty() { "(none)".to_string() } else { questions.join("\n") });

    let rituals: Vec<String> = db
        .with(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT m.source, m.text, m.created_at FROM messages m JOIN chats ON chats.id = m.chat_id
                 WHERE chats.agent_id = ?1 AND chats.side_of IS NULL AND m.role = 'user' AND m.source LIKE 'Ritual: %' AND m.created_at > ?2
                 ORDER BY m.id DESC LIMIT 5",
            )?;
            let rows = stmt.query_map(params![agent.id, since], |r| {
                let (source, body, at): (String, String, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(format!("- {source}, {}: {}", clock(at), short(&body, 400)))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    text.push_str("\n\nRituals that messaged you since your last check-in, with what set them off:\n");
    text.push_str(&if rituals.is_empty() { "(none)".to_string() } else { rituals.join("\n") });

    let midnight = crate::budgets::window_start(crate::budgets::Period::Day, &now).timestamp_millis();
    let drafts: Vec<String> = db
        .with(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT channel, recipients, subject, state FROM drafts WHERE agent_id = ?1 AND created_at >= ?2 ORDER BY created_at",
            )?;
            let rows = stmt.query_map(params![agent.id, midnight], |r| {
                let (channel, to, subject, state): (String, String, Option<String>, String) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                let to: Vec<String> = serde_json::from_str(&to).unwrap_or_default();
                let subject = subject.map(|s| format!(", \"{s}\"")).unwrap_or_default();
                Ok(format!("- {channel} to {}{subject} ({})", to.join(", "), if state == "draft" { "waiting" } else { state.as_str() }))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    text.push_str("\n\nYour drafts today:\n");
    text.push_str(&if drafts.is_empty() { "(none)".to_string() } else { drafts.join("\n") });

    text.push_str(
        "\n\nIf nothing needs the person, reply with exactly the word NOTHING and nothing else. Otherwise act only through \
         Grimoire's tools: ask_person to put a question or decision in their inbox, draft_message to draft something for \
         them to send, update_ledger to keep your ledger current, and remember to save something worth keeping. \
         search_chats looks back through your past chats. Don't ask again what an open question already asks. You can't \
         run shell commands, message other familiars, or start helpers here. When you've acted, end with one short \
         sentence saying what you did.",
    );
    text
}

/// One check-in or memory review, for the person to open later.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub agent_id: String,
    /// Its hidden chat, which holds the transcript.
    pub chat_id: String,
    /// "running", "done", "failed", "timeout", "stopped", or "interrupted".
    pub status: String,
    pub summary: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// A familiar's recent check-ins, newest first. Memory reviews leave none.
pub fn list(db: &Db, agent_id: &str, limit: i64) -> Result<Vec<Run>, String> {
    db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT id, agent_id, chat_id, status, summary, started_at, finished_at FROM checkin_runs
             WHERE agent_id = ?1 AND kind = ?2 ORDER BY started_at DESC, rowid DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![agent_id, KIND_CHECKIN, limit], |r| {
            Ok(Run {
                id: r.get(0)?,
                agent_id: r.get(1)?,
                chat_id: r.get(2)?,
                status: r.get(3)?,
                summary: r.get(4)?,
                started_at: r.get(5)?,
                finished_at: r.get(6)?,
            })
        })?;
        rows.collect()
    })
}

/// Saves a run and its hidden chat, and starts watching the chat's tool calls.
pub(crate) fn begin(db: &Db, agent_id: &str, kind: &str, title: &str) -> Result<(String, String), String> {
    let chat = side::create(db, agent_id, agent_id, title)?;
    let id = uuid::Uuid::new_v4().to_string();
    db.with(|c| {
        c.execute(
            "INSERT INTO checkin_runs (id, agent_id, chat_id, kind, status, started_at) VALUES (?1, ?2, ?3, ?4, 'running', ?5)",
            params![id, agent_id, chat.id, kind, now_ms()],
        )
    })?;
    lanes().insert(chat.id.clone(), Watch { review: kind == KIND_REVIEW, used: Vec::new() });
    Ok((id, chat.id))
}

/// Stops watching a hidden chat and returns the surfacing tools it used.
pub(crate) fn release(chat_id: &str) -> Vec<String> {
    lanes().remove(chat_id).map(|w| w.used).unwrap_or_default()
}

fn delete_chat(db: &Db, chat_id: &str) -> Result<(), String> {
    db.with(|c| c.execute("DELETE FROM chats WHERE id = ?1", params![chat_id]).map(|_| ()))
}

/// Records how a check-in ended and returns the note for its familiar's settings. A NOTHING reply that
/// put nothing in front of the person deletes the hidden chat, and with it the run.
pub fn settle(db: &Db, run_id: &str, chat_id: &str, ending: &Ending, used: &[String]) -> Result<String, String> {
    let (status, summary) = match ending {
        Ending::Done(reply) if is_nothing(reply) && used.is_empty() => {
            delete_chat(db, chat_id)?;
            return Ok("Nothing needed you.".into());
        }
        Ending::Done(reply) => {
            let mut did: Vec<&str> = Vec::new();
            if used.iter().any(|t| t == "ask_person") {
                did.push("asked you in the inbox");
            }
            if used.iter().any(|t| t == "draft_message") {
                did.push("drafted a message");
            }
            let said = if is_nothing(reply) || reply.trim().is_empty() { String::new() } else { short(reply, 300) };
            let summary = match (did.is_empty(), said.is_empty()) {
                (true, true) => "Finished without a reply.".to_string(),
                (true, false) => said,
                (false, true) => format!("It {}.", did.join(" and ")),
                (false, false) => format!("It {}. {said}", did.join(" and ")),
            };
            ("done", summary)
        }
        Ending::Failed(reason) => ("failed", short(reason, 300)),
        Ending::Stopped => ("stopped", "Stopped before it finished.".to_string()),
        Ending::TimedOut => ("timeout", format!("Ran out of time after {} minutes.", TIMEOUT.as_secs() / 60)),
    };
    db.with(|c| {
        c.execute(
            "UPDATE checkin_runs SET status = ?2, summary = ?3, finished_at = ?4 WHERE id = ?1",
            params![run_id, status, summary, now_ms()],
        )
    })?;
    Ok(if status == "done" { format!("Checked in: {summary}") } else { format!("The last check-in didn't finish: {summary}") })
}

/// Runs one hidden turn on its own lane, supervised like a helper's, and lets the lane go after.
async fn hidden(runtime: &Arc<Runtime>, agent_id: &str, chat_id: &str, prompt: &str, source: &str, session: LaneSession) -> Ending {
    let (startup, stop) = (Startup::default(), Notify::new());
    let key = side::lane_key(agent_id, chat_id);
    let turn = Hidden { chat_id, shown: prompt, source: Some(source), prompt, session, workspace_only: true, origin: "ritual" };
    let ending = helpers::supervise(runtime.hidden_turn(turn, &startup), &stop, TIMEOUT, &startup, || runtime.stop_lane(&key)).await;
    runtime.forget_lane(&key);
    // Nothing runs in the lane again, so a tool server left over from it can't call in.
    crate::tools::revoke(&key);
    ending
}

/// Runs a familiar's check-in in the background, unless something says to skip it.
pub fn spawn(db: Arc<Db>, runtime: Arc<Runtime>, app: AppHandle, agent_id: String) {
    tauri::async_runtime::spawn(async move {
        run(&db, &runtime, &agent_id).await;
        let _ = app.emit(CHANGED, ());
    });
}

async fn run(db: &Db, runtime: &Arc<Runtime>, agent_id: &str) {
    let Ok(Some(agent)) = db.get_agent(agent_id) else { return };
    let Some(_running) = claim(agent_id) else {
        return note(db, agent_id, "Skipped because a check-in or review was still running.");
    };
    // Read Codex's limits only when they could matter, since that starts Codex.
    let needs_codex = agent.provider == Provider::Codex
        && crate::budgets::plan_guard(db).enabled
        && !runtime.is_busy(agent_id)
        && crate::budgets::check_turn(db, agent_id).is_ok();
    let codex = if needs_codex { runtime.codex_rate_limits().await.ok() } else { None };
    if let Some(limits) = &codex {
        crate::budgets::remember_codex(db, limits);
    }
    let now = now_ms();
    // Looked at after reading the limits, which can take a while, so a turn that started meanwhile counts.
    let busy = runtime.is_busy(agent_id) || in_room_turn(db, agent_id);
    if let Some(reason) = skip_reason(db, &agent, busy, crate::tools::LAUNCH.get().is_some(), codex.as_ref(), now) {
        eprintln!("Skipped {}'s check-in: {reason}", agent.name);
        return note(db, agent_id, &format!("Skipped: {reason}"));
    }
    let last = get(db, agent_id).ok().and_then(|s| s.last_run_at);
    let since = last.unwrap_or(0).max(now - 86_400_000);
    let text = prompt(db, &agent, Local::now(), since);
    let (run_id, chat_id) = match begin(db, agent_id, KIND_CHECKIN, CHECKIN_SOURCE) {
        Ok(ids) => ids,
        Err(e) => return note(db, agent_id, &format!("The last check-in didn't start: {e}")),
    };
    let ending = hidden(runtime, agent_id, &chat_id, &text, CHECKIN_SOURCE, LaneSession::Fresh).await;
    let used = release(&chat_id);
    let summary = settle(db, &run_id, &chat_id, &ending, &used).unwrap_or_else(|e| format!("The last check-in didn't save: {e}"));
    let _ = db.with(|c| c.execute("UPDATE checkins SET last_run_at = ?2, last_note = ?3 WHERE agent_id = ?1", params![agent_id, now, summary]));
}

/// Why an automatic or chat-switch memory review is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTrigger {
    ChatSwitch,
    Inactivity,
    TurnCount,
}

/// One main chat due for a memory review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewJob {
    pub agent_id: String,
    pub prior_chat_id: String,
    pub through_id: i64,
    pub session_id: String,
    pub trigger: ReviewTrigger,
}

struct HumanTurn {
    id: i64,
    has_active_job: bool,
    finished: bool,
}

struct ChatActivity {
    human_messages: i64,
    last_human_id: i64,
    completed_user_turns: Vec<i64>,
    through_id: i64,
    last_activity_at: i64,
    has_in_flight_turn: bool,
}

fn finish_human_turn(turn: HumanTurn, completed: &mut Vec<i64>) {
    if !turn.has_active_job && turn.finished {
        completed.push(turn.id);
    }
}

fn chat_activity_on(c: &Connection, chat_id: &str, through: i64, chat_updated_at: i64) -> rusqlite::Result<ChatActivity> {
    let mut stmt = c.prepare_cached(
        "SELECT m.id, m.role, m.status, m.source, m.created_at, m.updated_at, j.state
         FROM messages m
         LEFT JOIN turn_jobs j ON j.message_id = m.id
         WHERE m.chat_id = ?1 AND m.id > ?2
         ORDER BY m.id ASC",
    )?;
    let rows = stmt.query_map(params![chat_id, through], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, Option<i64>>(5)?,
            r.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut activity = ChatActivity {
        human_messages: 0,
        last_human_id: 0,
        completed_user_turns: Vec::new(),
        through_id: through,
        last_activity_at: chat_updated_at,
        has_in_flight_turn: false,
    };
    let mut open_turn: Option<HumanTurn> = None;
    for row in rows {
        let (id, role, status, source, created_at, updated_at, job_state) = row?;
        let at = updated_at.unwrap_or(created_at).max(created_at);
        activity.last_activity_at = activity.last_activity_at.max(at);
        if !matches!(status.as_str(), "queued" | "paused" | "cancelled") {
            activity.through_id = activity.through_id.max(id);
        }
        if matches!(job_state.as_deref(), Some("running" | "queued")) || status == "queued" || status == "streaming" {
            activity.has_in_flight_turn = true;
        }
        match role.as_str() {
            "user" | crate::calls::HEARD => {
                if let Some(turn) = open_turn.take() {
                    finish_human_turn(turn, &mut activity.completed_user_turns);
                }
                if source.is_none() && status == "done" {
                    activity.human_messages += 1;
                    activity.last_human_id = id;
                    let has_active_job = matches!(job_state.as_deref(), Some("running" | "queued" | "interrupted" | "paused"));
                    open_turn = Some(HumanTurn { id, has_active_job, finished: false });
                }
            }
            "assistant" | "tool" | "error" => {
                if let Some(turn) = open_turn.as_mut() {
                    turn.finished = role != "error" && status == "done";
                }
            }
            _ => {}
        }
    }
    if let Some(turn) = open_turn.take() {
        finish_human_turn(turn, &mut activity.completed_user_turns);
    }
    Ok(activity)
}

pub(crate) fn completed_requests(db: &Db, chat_id: &str, through: i64) -> Result<Vec<i64>, String> {
    db.with(|c| {
        let cursor = c.query_row("SELECT through_id FROM chat_reviews WHERE chat_id=?1", [chat_id], |r| r.get(0)).optional()?.unwrap_or(0);
        let activity = chat_activity_on(c, chat_id, cursor, 0)?;
        Ok(activity.completed_user_turns.into_iter().filter(|id| *id <= through).collect())
    })
}

/// The newest message in `chat_id` to mark as reviewed, when the person has sent at least
/// `REVIEW_AFTER` messages there since its last review.
pub fn review_due(db: &Db, chat_id: &str) -> Result<Option<i64>, String> {
    db.with(|c| {
        let through: i64 = c.query_row("SELECT through_id FROM chat_reviews WHERE chat_id = ?1", params![chat_id], |r| r.get(0)).optional()?.unwrap_or(0);
        let updated_at: i64 = c.query_row("SELECT updated_at FROM chats WHERE id = ?1", params![chat_id], |r| r.get(0)).optional()?.unwrap_or(0);
        let activity = chat_activity_on(c, chat_id, through, updated_at)?;
        if activity.has_in_flight_turn || activity.human_messages < REVIEW_AFTER || activity.through_id <= through {
            return Ok(None);
        }
        Ok(Some(activity.through_id))
    })
}

/// Retry delay after `failures` consecutive failed review attempts for the same `through_id`,
/// or `None` once `MAX_REVIEW_FAILURES` is reached.
pub fn review_retry_delay_ms(failures: i64) -> Option<i64> {
    if failures <= 0 || failures >= MAX_REVIEW_FAILURES {
        return None;
    }
    let idx = (failures - 1).min((REVIEW_RETRY_BACKOFF_MS.len() - 1) as i64) as usize;
    Some(REVIEW_RETRY_BACKOFF_MS[idx])
}

fn mark_reviewed(db: &Db, chat_id: &str, through: i64) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "INSERT INTO chat_reviews (chat_id, through_id) VALUES (?1, ?2)
             ON CONFLICT(chat_id) DO UPDATE SET through_id = MAX(through_id, ?2)",
            params![chat_id, through],
        )
        .map(|_| ())
    })
}

fn mark_review_pending(db: &Db, chat_id: &str, through: i64, now: i64) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "INSERT INTO chat_review_state (chat_id, pending_through_id, failures, failed_through_id, retry_after, deferred_until, last_error, updated_at)
             VALUES (?1, ?2, 0, 0, NULL, NULL, NULL, ?3)
             ON CONFLICT(chat_id) DO UPDATE SET
               pending_through_id = MAX(COALESCE(pending_through_id, 0), ?2),
               failures = 0,
               failed_through_id = 0,
               retry_after = NULL,
               deferred_until = NULL,
               last_error = NULL,
               updated_at = ?3",
            params![chat_id, through, now],
        )
        .map(|_| ())
    })
}

fn record_review_failure(db: &Db, chat_id: &str, through: i64, reason: &str, now: i64) -> Result<(), String> {
    db.with(|c| {
        let (prev_failures, prev_through): (i64, i64) = c
            .query_row(
                "SELECT failures, failed_through_id FROM chat_review_state WHERE chat_id = ?1",
                params![chat_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, 0));
        let failures = if through > prev_through { 1 } else { prev_failures + 1 };
        let retry_after = review_retry_delay_ms(failures).map(|delay| now + delay);
        c.execute(
            "INSERT INTO chat_review_state (chat_id, pending_through_id, failures, failed_through_id, retry_after, deferred_until, last_error, updated_at)
             VALUES (?1, NULL, ?2, ?3, ?4, NULL, ?5, ?6)
             ON CONFLICT(chat_id) DO UPDATE SET
               failures = ?2,
               failed_through_id = ?3,
               retry_after = ?4,
               deferred_until = NULL,
               last_error = ?5,
               updated_at = ?6",
            params![chat_id, failures, through, retry_after, short(reason, 300), now],
        )
        .map(|_| ())
    })
}

fn defer_review(db: &Db, chat_id: &str, deferred_until: i64, reason: &str, now: i64) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "INSERT INTO chat_review_state (chat_id, pending_through_id, failures, failed_through_id, retry_after, deferred_until, last_error, updated_at)
             VALUES (?1, NULL, 0, 0, NULL, ?2, ?3, ?4)
             ON CONFLICT(chat_id) DO UPDATE SET
               deferred_until = MAX(COALESCE(deferred_until, 0), ?2),
               last_error = ?3,
               updated_at = ?4",
            params![chat_id, deferred_until, short(reason, 300), now],
        )
        .map(|_| ())
    })
}

fn clear_review_state(db: &Db, chat_id: &str) -> Result<(), String> {
    db.with(|c| c.execute("DELETE FROM chat_review_state WHERE chat_id = ?1", params![chat_id]).map(|_| ()))
}

fn chat_session(db: &Db, chat_id: &str) -> Option<String> {
    db.with(|c| {
        c.query_row(
            "SELECT session_id FROM chats WHERE id = ?1 AND side_of IS NULL",
            params![chat_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map(Option::flatten)
    })
    .ok()
    .flatten()
    .filter(|s| !s.trim().is_empty())
}

struct CandidateRow {
    chat_id: String,
    agent_id: String,
    session_id: String,
    updated_at: i64,
    settings: String,
    reviewed_through: i64,
    pending_through_id: Option<i64>,
    failures: i64,
    failed_through_id: i64,
    retry_after: Option<i64>,
    deferred_until: Option<i64>,
}

/// Evaluates all opt-in local tool familiars' main chats and returns at most one due chat review
/// per familiar, plus the soonest future timestamp (always `> now`) when another review comes due.
pub fn due_reviews(db: &Db, now: i64) -> Result<(Vec<ReviewJob>, Option<i64>), String> {
    due_reviews_filtered(db, now, None)
}

fn due_reviews_filtered(db: &Db, now: i64, only_agent: Option<&str>) -> Result<(Vec<ReviewJob>, Option<i64>), String> {
    let rows: Vec<CandidateRow> = db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT c.id, c.agent_id, c.session_id, c.updated_at, ci.settings,
                    COALESCE(r.through_id, 0), s.pending_through_id, COALESCE(s.failures, 0),
                    COALESCE(s.failed_through_id, 0), s.retry_after, s.deferred_until
             FROM chats c
             JOIN agents a ON a.id = c.agent_id
             JOIN checkins ci ON ci.agent_id = c.agent_id
             LEFT JOIN chat_reviews r ON r.chat_id = c.id
             LEFT JOIN chat_review_state s ON s.chat_id = c.id
             WHERE c.side_of IS NULL
               AND (c.id = a.chat_id OR s.pending_through_id IS NOT NULL)
               AND c.session_id IS NOT NULL
               AND TRIM(c.session_id) != ''
               AND a.host IS NULL
               AND (?1 IS NULL OR c.agent_id = ?1)
               AND EXISTS (
                 SELECT 1 FROM messages m
                 WHERE m.chat_id = c.id
                   AND m.id > COALESCE(r.through_id, 0)
                   AND m.role = 'user'
                   AND m.source IS NULL
                   AND m.status = 'done'
               )",
        )?;
        let rows = stmt.query_map(params![only_agent], |r| {
            Ok(CandidateRow {
                chat_id: r.get(0)?,
                agent_id: r.get(1)?,
                session_id: r.get(2)?,
                updated_at: r.get(3)?,
                settings: r.get(4)?,
                reviewed_through: r.get(5)?,
                pending_through_id: r.get(6)?,
                failures: r.get(7)?,
                failed_through_id: r.get(8)?,
                retry_after: r.get(9)?,
                deferred_until: r.get(10)?,
            })
        })?;
        rows.collect()
    })?;

    let mut agent_allowed: HashMap<String, bool> = HashMap::new();
    let mut best_by_agent: HashMap<String, (i64, ReviewJob)> = HashMap::new();
    let mut soonest: Option<i64> = None;

    for row in rows {
        let Ok(settings) = serde_json::from_str::<Settings>(&row.settings) else { continue };
        if !settings.review_chats {
            continue;
        }
        let allowed = *agent_allowed.entry(row.agent_id.clone()).or_insert_with(|| {
            db.get_agent(&row.agent_id)
                .ok()
                .flatten()
                .is_some_and(|agent| agent.host.is_none() && agent.provider.codex_or_claude())
        });
        if !allowed {
            continue;
        }
        let activity = db.with(|c| chat_activity_on(c, &row.chat_id, row.reviewed_through, row.updated_at))?;
        if activity.human_messages < REVIEW_AFTER || activity.through_id <= row.reviewed_through {
            continue;
        }
        if activity.has_in_flight_turn {
            let recheck = now + BUSY_RECHECK_MS;
            soonest = Some(soonest.map_or(recheck, |s| s.min(recheck)));
            continue;
        }
        let (failures, retry_after) = if row.failures > 0 && activity.through_id > row.failed_through_id {
            (0, None)
        } else {
            (row.failures, row.retry_after)
        };
        if failures >= MAX_REVIEW_FAILURES {
            continue;
        }
        let pending_due = row.pending_through_id.is_some_and(|p| p > row.reviewed_through && activity.last_human_id <= p);
        let (trigger, trigger_due_at) = if activity.completed_user_turns.len() >= REVIEW_TURNS {
            (ReviewTrigger::TurnCount, activity.last_activity_at.min(now))
        } else if pending_due {
            (ReviewTrigger::ChatSwitch, activity.last_activity_at.min(now))
        } else {
            (ReviewTrigger::Inactivity, activity.last_activity_at.saturating_add(REVIEW_IDLE_MS))
        };
        let mut effective_due_at = trigger_due_at;
        if let Some(at) = retry_after {
            effective_due_at = effective_due_at.max(at);
        }
        if let Some(at) = row.deferred_until {
            effective_due_at = effective_due_at.max(at);
        }
        if effective_due_at <= now {
            let job = ReviewJob {
                agent_id: row.agent_id.clone(),
                prior_chat_id: row.chat_id,
                through_id: activity.through_id,
                session_id: row.session_id,
                trigger,
            };
            match best_by_agent.get(&row.agent_id) {
                Some((best_at, best_job)) if (*best_at, best_job.prior_chat_id.as_str()) <= (effective_due_at, job.prior_chat_id.as_str()) => {}
                _ => {
                    best_by_agent.insert(row.agent_id, (effective_due_at, job));
                }
            }
        } else {
            soonest = Some(soonest.map_or(effective_due_at, |s| s.min(effective_due_at)));
        }
    }

    let mut jobs: Vec<ReviewJob> = best_by_agent.into_values().map(|(_, job)| job).collect();
    jobs.sort_by(|a, b| a.agent_id.cmp(&b.agent_id).then_with(|| a.prior_chat_id.cmp(&b.prior_chat_id)));
    Ok((jobs, soonest))
}

fn defer_agent_reviews(db: &Db, agent_id: &str, prior_chat_id: &str, retry_after: i64, reason: &str, now: i64) -> Result<(), String> {
    defer_review(db, prior_chat_id, retry_after, reason, now)?;
    // Also defer any other currently-due chats of the same agent so an agent-wide budget or plan
    // guard skip doesn't immediately re-probe the provider for a sibling chat.
    while let Ok((jobs, _)) = due_reviews_filtered(db, now, Some(agent_id)) {
        if jobs.is_empty() {
            break;
        }
        let mut progressed = false;
        for job in jobs {
            if job.prior_chat_id != prior_chat_id {
                defer_review(db, &job.prior_chat_id, retry_after, reason, now)?;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    Ok(())
}

async fn review_chat(db: &Db, runtime: &Arc<Runtime>, job: &ReviewJob, lane: &str) -> Ending {
    let agent = &job.agent_id;
    let context = match crate::memory::learning::prepare(db, agent, &job.prior_chat_id, job.through_id) {
        Ok(context) => context,
        Err(error) => return Ending::Failed(error),
    };
    let session = job.session_id.clone();
    let result = hidden(runtime, agent, lane, &context.prompt, REVIEW_SOURCE, LaneSession::Fork(session)).await;
    if let Ending::Done(reply) = &result {
        if let Err(error) = context.finish(db, reply) {
            return Ending::Failed(error);
        }
        runtime.memory_changed();
    }
    result
}

/// A check-in and a memory review share one background slot per familiar.
pub fn try_spawn_review(db: Arc<Db>, runtime: Arc<Runtime>, job: ReviewJob) -> bool {
    if runtime.is_busy(&job.agent_id) || in_room_turn(&db, &job.agent_id) {
        return false;
    }
    let Some(claim) = claim(&job.agent_id) else { return false };
    tauri::async_runtime::spawn(async move {
        run_review(&db, &runtime, job).await;
        // Release the per-agent claim before waking the scheduler so a waiting second chat can run immediately.
        drop(claim);
        runtime.wake_scheduler();
    });
    true
}

async fn run_review(db: &Db, runtime: &Arc<Runtime>, job: ReviewJob) {
    let Ok(Some(agent)) = db.get_agent(&job.agent_id) else { return };
    if !eligible_for_review(db, &agent) {
        return;
    }
    let tools_on = crate::tools::LAUNCH.get().is_some();
    let busy = runtime.is_busy(&agent.id) || in_room_turn(db, &agent.id);
    let budget_ok = crate::budgets::check_turn(db, &agent.id).is_ok();
    // Read Codex's limits only when they could matter, since that starts Codex.
    let needs_codex = agent.provider == Provider::Codex && crate::budgets::plan_guard(db).enabled && tools_on && !busy && budget_ok;
    let codex = if needs_codex { runtime.codex_rate_limits().await.ok() } else { None };
    if let Some(limits) = &codex {
        crate::budgets::remember_codex(db, limits);
    }
    let now = now_ms();
    // Looked at after reading the limits, which can take a while, so a turn that started meanwhile counts.
    let busy = runtime.is_busy(&agent.id) || in_room_turn(db, &agent.id);
    match review_skip_reason(db, &agent, busy, tools_on, codex.as_ref(), now) {
        Some(ReviewSkip::Ineligible(_)) => return,
        Some(ReviewSkip::Busy(reason)) => {
            eprintln!("Deferred {}'s memory review: {reason}", agent.name);
            return;
        }
        Some(ReviewSkip::Deferred(reason)) => {
            eprintln!("Deferred {}'s memory review: {reason}", agent.name);
            let _ = defer_agent_reviews(db, &agent.id, &job.prior_chat_id, now + REVIEW_DEFER_MS, &reason, now);
            return;
        }
        None => {}
    }
    // A fresh turn or session while checking limits may have moved the idle deadline.
    if chat_session(db, &job.prior_chat_id).as_ref() != Some(&job.session_id)
        || review_due(db, &job.prior_chat_id).ok().flatten() != Some(job.through_id) {
        return;
    }
    let through = job.through_id;
    let (_, review_chat_id) = match begin(db, &agent.id, KIND_REVIEW, REVIEW_SOURCE) {
        Ok(ids) => ids,
        Err(e) => {
            let _ = record_review_failure(db, &job.prior_chat_id, through, &e, now_ms());
            return;
        }
    };
    let ending = review_chat(db, runtime, &job, &review_chat_id).await;
    release(&review_chat_id);
    reviewed(db, &job.prior_chat_id, through, &ending);
    // What it saved shows in the familiar's memory, credited to it, so the transcript goes.
    let _ = delete_chat(db, &review_chat_id);
}

/// When the person starts a new chat with a familiar that reviews its chats, gives the chat they
/// left one hidden turn, on a copy of its session, to save what's worth remembering.
pub fn after_new_chat(db: &Arc<Db>, runtime: &Arc<Runtime>, agent_id: &str, left: &str) {
    let Ok(Some(agent)) = db.get_agent(agent_id) else { return };
    if !eligible_for_review(db, &agent) {
        return;
    }
    let Some(session) = chat_session(db, left) else { return };
    let Ok(Some(through)) = review_due(db, left) else { return };
    let _ = mark_review_pending(db, left, through, now_ms());
    let job = ReviewJob {
        agent_id: agent_id.to_string(),
        prior_chat_id: left.to_string(),
        through_id: through,
        session_id: session,
        trigger: ReviewTrigger::ChatSwitch,
    };
    if !try_spawn_review(db.clone(), runtime.clone(), job) {
        runtime.wake_scheduler();
    }
}

/// Advance the cursor only after the proposed changes have been applied.
pub(crate) fn reviewed_at(db: &Db, chat: &str, through: i64, ending: &Ending, now: i64) {
    let reason = match ending {
        Ending::Done(_) => match mark_reviewed(db, chat, through) {
            Ok(()) => {
                let _ = clear_review_state(db, chat);
                return;
            }
            Err(error) => error,
        },
        Ending::Failed(reason) => reason.clone(),
        Ending::Stopped => "Stopped before it finished.".into(),
        Ending::TimedOut => format!("Ran out of time after {} minutes.", TIMEOUT.as_secs() / 60),
    };
    if let Err(error) = record_review_failure(db, chat, through, &reason, now) {
        eprintln!("Could not schedule the next memory review: {error}");
    }
}

/// Counts a chat as reviewed through `through` only when its review finished, so a failed one runs
/// again the next time.
fn reviewed(db: &Db, chat_id: &str, through: i64, ending: &Ending) {
    reviewed_at(db, chat_id, through, ending, now_ms());
}

/// Closes check-ins and reviews cut off when Grimoire last quit. A review's hidden chat goes, since
/// nobody opens one; a check-in stays listed as interrupted.
pub fn recover(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "DELETE FROM chats WHERE id IN (SELECT chat_id FROM checkin_runs WHERE kind = ?1 AND status = 'running')",
            params![KIND_REVIEW],
        )?;
        c.execute(
            "UPDATE checkin_runs SET status = 'interrupted', summary = 'Grimoire quit while it ran.', finished_at = ?1 WHERE status = 'running'",
            params![now_ms()],
        )?;
        // Transient deferrals (busy/budget/plan guard/tools off) re-check fresh on launch,
        // while error backoff stays intact.
        c.execute(
            "UPDATE chat_review_state SET deferred_until = NULL WHERE deferred_until IS NOT NULL",
            [],
        )
        .map(|_| ())
    })
}

/// One past message `search_chats` found.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// "chat" or "room".
    pub place: String,
    pub title: String,
    pub message_id: i64,
    /// "the person", "you", or another familiar's name in a room.
    pub from: String,
    pub snippet: String,
    pub at: i64,
}

/// The words of a search, at most 8, split at anything but letters and digits like the chat search index.
fn words(query: &str) -> Vec<String> {
    query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(8).map(str::to_lowercase).collect()
}

/// The part of `text` around the first of `words`, about 200 characters.
fn excerpt(text: &str, words: &[String]) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Lowercase it a character at a time, remembering where each lowercase byte came from, since
    // lowercasing can change a character's length.
    let (mut lower, mut origin) = (String::new(), Vec::new());
    for (i, c) in flat.char_indices() {
        let before = lower.len();
        lower.extend(c.to_lowercase());
        origin.extend(std::iter::repeat_n(i, lower.len() - before));
    }
    let at = words.iter().filter_map(|w| lower.find(w.as_str())).min().map_or(0, |p| origin[p]);
    let start = flat[..at].char_indices().rev().nth(80).map_or(0, |(i, _)| i);
    let lead = if start > 0 { "…" } else { "" };
    format!("{lead}{}", short(&flat[start..], 200))
}

/// Whether `text` has every word, the last one as the start of a word, like the chat search index.
fn has_words(text: &str, words: &[String]) -> bool {
    let tokens: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect();
    words.iter().enumerate().all(|(i, w)| tokens.iter().any(|t| if i + 1 == words.len() { t.starts_with(w.as_str()) } else { t == w }))
}

/// Searches `agent_id`'s own chats, then the rooms it was in, best matches first. Never another
/// familiar's chats, and never hidden chats.
pub fn search(db: &Db, agent_id: &str, query: &str, limit: i64) -> Result<Vec<Found>, String> {
    let Some(fts) = crate::chats::fts_query(query) else { return Ok(Vec::new()) };
    let words = words(query);
    let limit = limit.clamp(1, SEARCH_MAX);
    let rows: Vec<(i64, String, String, String, i64)> = db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT m.id, chats.title, m.role, m.text, m.created_at FROM messages_fts
             JOIN messages m ON m.id = messages_fts.rowid
             JOIN chats ON chats.id = m.chat_id
             WHERE messages_fts MATCH ?1 AND chats.agent_id = ?2 AND chats.side_of IS NULL
             ORDER BY bm25(messages_fts), m.id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![fts, agent_id, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect()
    })?;
    let mut found: Vec<Found> = rows
        .into_iter()
        .map(|(id, title, role, text, at)| Found {
            place: "chat".into(),
            title,
            message_id: id,
            from: if role == "user" { "the person".into() } else { "you".into() },
            snippet: excerpt(&text, &words),
            at,
        })
        .collect();
    if (found.len() as i64) < limit {
        // Rooms aren't in the search index, so read their messages a page at a time, newest first, and
        // match them here until there are enough.
        let wanted = (limit - found.len() as i64) as usize;
        let (mut rooms, mut before) = (Vec::new(), i64::MAX);
        while rooms.len() < wanted {
            let page: Vec<RoomRow> = db.with(|c| {
                let mut stmt = c.prepare_cached(
                    "SELECT r.id, rooms.title, r.kind, r.agent_id, r.name, r.text, r.created_at FROM room_messages r JOIN rooms ON rooms.id = r.room_id
                     WHERE r.room_id IN (SELECT room_id FROM room_members WHERE agent_id = ?1 UNION SELECT room_id FROM room_messages WHERE agent_id = ?1)
                     AND r.kind IN ('user', 'reply') AND r.id < ?2 ORDER BY r.id DESC LIMIT ?3",
                )?;
                let rows = stmt.query_map(params![agent_id, before, ROOM_PAGE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?;
                rows.collect()
            })?;
            let Some(last) = page.last() else { break };
            before = last.0;
            rooms.extend(page.into_iter().filter(|row| has_words(&row.5, &words)));
        }
        rooms.truncate(wanted);
        found.extend(rooms.into_iter().map(|(id, title, kind, author, name, text, at)| Found {
            place: "room".into(),
            title,
            message_id: id,
            from: match (kind.as_str(), author) {
                ("user", _) => "the person".to_string(),
                (_, Some(author)) if author == agent_id => "you".to_string(),
                _ => name.unwrap_or_else(|| "another familiar".into()),
            },
            snippet: excerpt(&text, &words),
            at,
        }));
    }
    Ok(found)
}

/// Exact search covers the full transcript. Related search also checks recent messages by meaning.
fn related_chats(db: &Db, agent_id: &str, query: &str, limit: i64) -> Result<Vec<Found>, String> {
    let rows: Vec<Found> = db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT m.id, c.title, m.role, substr(m.text,1,700), m.created_at FROM chats c JOIN messages m ON m.chat_id=c.id
             WHERE c.agent_id=?1 AND m.agent_id=?1 AND c.side_of IS NULL AND m.role IN ('user','assistant') AND m.status='done'
             ORDER BY m.id DESC LIMIT 100"
        )?;
        let rows = stmt.query_map(params![agent_id], |r| Ok(Found {
            place: "chat".into(), message_id: r.get(0)?, title: r.get(1)?,
            from: if r.get::<_, String>(2)? == "user" { "the person".into() } else { "you".into() },
            snippet: r.get(3)?, at: r.get(4)?,
        }))?;
        rows.collect()
    })?;
    let texts = rows.iter().map(|r| r.snippet.clone()).collect::<Vec<_>>();
    let ranked = crate::recall::ranked(query, &texts, limit.clamp(1, SEARCH_MAX) as usize);
    Ok(ranked.into_iter().map(|i| Found { snippet: short(&rows[i].snippet, 200), ..rows[i].clone() }).collect())
}

pub fn definitions() -> Vec<Value> {
    vec![json!({
        "name": SEARCH_TOOL,
        "description": "Search your own past chats with the person, and the rooms you were in, for words. Returns up to 20 matches, best first, each with the chat or room title, the date, who wrote it, a snippet, and the message id. Use it to recall what was said or decided before. You only ever see your own chats.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for. Every word must match; the last can be the start of a word." },
                "related": { "type": "boolean", "description": "Also match recent chat messages by meaning. Exact search always covers your entire history." },
                "limit": { "type": "integer", "minimum": 1, "maximum": SEARCH_MAX, "description": "How many matches to return. Defaults to 10." }
            },
            "required": ["query"]
        }
    })]
}

/// Runs `search_chats` for the familiar `caller`, which the tool socket took from the connection.
pub fn search_tool(db: &Db, caller: &str, arguments: &Value) -> Result<String, String> {
    db.get_agent(caller)?.ok_or("Only a familiar can search its chats.")?;
    let query = arguments.get("query").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if words(query).is_empty() {
        return Err("Give some words to search for.".into());
    }
    let limit = arguments.get("limit").and_then(Value::as_i64).unwrap_or(10);
    let mut found = search(db, caller, query, limit)?;
    let remaining = limit.clamp(1, SEARCH_MAX) - found.len() as i64;
    if remaining > 0 && (found.is_empty() || arguments.get("related").and_then(Value::as_bool) == Some(true)) {
        let mut seen: HashSet<_> = found.iter().filter(|row| row.place == "chat").map(|row| row.message_id).collect();
        found.extend(related_chats(db, caller, query, limit)?.into_iter().filter(|row| seen.insert(row.message_id)).take(remaining as usize));
    }
    if found.is_empty() {
        return Ok(format!("Nothing in your past chats matches \"{query}\"."));
    }
    let list: Vec<Value> = found
        .iter()
        .map(|f| {
            let date = Local.timestamp_millis_opt(f.at).single().map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
            json!({ "in": f.place, "title": f.title, "date": date, "from": f.from, "messageId": f.message_id, "snippet": f.snippet })
        })
        .collect();
    Ok(serde_json::to_string_pretty(&list).unwrap_or_default())
}

#[tauri::command]
pub fn get_checkins(state: State<AppState>, agent_id: String) -> Result<Status, String> {
    crate::link::local_only(&agent_id)?;
    get(&state.db, &agent_id)
}

#[tauri::command]
pub fn save_checkins(app: AppHandle, state: State<AppState>, agent_id: String, settings: Settings) -> Result<Status, String> {
    crate::link::local_only(&agent_id)?;
    let status = save(&state.db, &agent_id, settings, now_ms())?;
    state.scheduler.changed();
    let _ = app.emit(CHANGED, ());
    Ok(status)
}

#[tauri::command]
pub fn list_checkins(state: State<AppState>, agent_id: String) -> Result<Vec<Run>, String> {
    crate::link::local_only(&agent_id)?;
    list(&state.db, &agent_id, 20)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Avatar, Provider};
    use chrono::{FixedOffset, Timelike};

    fn at(s: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn hours(start: &str, end: &str, every: u32, days: Vec<u8>) -> Settings {
        Settings { enabled: true, every_minutes: every, start: start.into(), end: end.into(), days, review_chats: false }
    }

    fn familiar(db: &Db, id: &str, access: Access) -> Agent {
        let agent = Agent {
            id: id.into(),
            name: id.to_uppercase(),
            provider: Provider::Claude,
            model: None,
            workspace: format!("/tmp/{id}"),
            access,
            session_id: None,
            avatar: Avatar::for_seed(id),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        };
        db.insert_agent(&agent).unwrap();
        agent
    }

    #[test]
    fn runs_from_the_start_of_the_hours_every_interval() {
        let s = hours("09:00", "17:00", 30, vec![]);
        assert_eq!(next_run(&s, &at("2026-11-23T07:12:00-05:00")).unwrap(), at("2026-11-23T09:00:00-05:00"));
        assert_eq!(next_run(&s, &at("2026-11-23T09:00:00-05:00")).unwrap(), at("2026-11-23T09:30:00-05:00"));
        assert_eq!(next_run(&s, &at("2026-11-23T10:10:30-05:00")).unwrap(), at("2026-11-23T10:30:00-05:00"));
        // The end is inside the hours, then the next run waits for tomorrow.
        assert_eq!(next_run(&s, &at("2026-11-23T16:45:00-05:00")).unwrap(), at("2026-11-23T17:00:00-05:00"));
        assert_eq!(next_run(&s, &at("2026-11-23T17:00:00-05:00")).unwrap(), at("2026-11-24T09:00:00-05:00"));
        // An interval that doesn't divide the hours stops before the end.
        let odd = hours("09:00", "10:00", 45, vec![]);
        assert_eq!(next_run(&odd, &at("2026-11-23T09:00:00-05:00")).unwrap(), at("2026-11-23T09:45:00-05:00"));
        assert_eq!(next_run(&odd, &at("2026-11-23T09:45:00-05:00")).unwrap(), at("2026-11-24T09:00:00-05:00"));
    }

    #[test]
    fn keeps_to_the_chosen_days() {
        let weekdays = hours("09:00", "17:00", 60, vec![1, 2, 3, 4, 5]);
        let friday_evening = at("2026-11-27T18:00:00-05:00");
        assert_eq!(friday_evening.weekday(), chrono::Weekday::Fri);
        assert_eq!(next_run(&weekdays, &friday_evening).unwrap(), at("2026-11-30T09:00:00-05:00"));
        assert!(!in_window(&weekdays, &at("2026-11-28T12:00:00-05:00")), "Saturday is off");
        assert!(in_window(&weekdays, &at("2026-11-27T12:00:00-05:00")));
    }

    #[test]
    fn hours_can_run_past_midnight() {
        // Friday night only: 22:00 to 02:00, which ends on Saturday.
        let night = hours("22:00", "02:00", 60, vec![5]);
        assert_eq!(next_run(&night, &at("2026-11-27T21:00:00-05:00")).unwrap(), at("2026-11-27T22:00:00-05:00"));
        assert_eq!(next_run(&night, &at("2026-11-27T23:30:00-05:00")).unwrap(), at("2026-11-28T00:00:00-05:00"));
        assert_eq!(next_run(&night, &at("2026-11-28T01:00:00-05:00")).unwrap(), at("2026-11-28T02:00:00-05:00"));
        assert_eq!(next_run(&night, &at("2026-11-28T02:00:00-05:00")).unwrap(), at("2026-12-04T22:00:00-05:00"));
        assert!(in_window(&night, &at("2026-11-28T01:30:00-05:00")), "Saturday 01:30 belongs to Friday night");
        assert!(!in_window(&night, &at("2026-11-28T22:30:00-05:00")), "Saturday night isn't chosen");
        // Equal start and end means all day, without running twice at midnight.
        let all_day = hours("00:00", "00:00", 360, vec![]);
        assert_eq!(next_run(&all_day, &at("2026-11-23T18:00:00-05:00")).unwrap(), at("2026-11-24T00:00:00-05:00"));
        assert!(in_window(&all_day, &at("2026-11-23T03:00:00-05:00")));
    }

    #[test]
    fn checks_settings() {
        assert!(hours("09:00", "17:00", 10, vec![]).checked().unwrap_err().contains("every 15 minutes"));
        assert!(hours("9am", "17:00", 15, vec![]).checked().is_err());
        assert!(hours("09:00", "17:00", 15, vec![0]).checked().is_err());
        assert_eq!(hours("09:00", "17:00", 15, vec![3, 1, 3]).checked().unwrap().days, vec![1, 3]);
        assert!(!Settings::default().enabled, "check-ins are off until the person turns them on");
    }

    #[test]
    fn toggling_reviews_keeps_the_next_check_in() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        let now = now_ms();
        let settings = hours("00:00", "00:00", 15, vec![]);
        let first = save(&db, "a", settings.clone(), now).unwrap().next_run_at.unwrap();
        let enabled = save(&db, "a", Settings { review_chats: true, ..settings }, now + 60_000).unwrap();
        assert_eq!(enabled.next_run_at, Some(first));
        assert!(enabled.settings.review_chats);
    }

    #[test]
    fn a_missed_check_in_runs_once_within_the_hours() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        familiar(&db, "b", Access::Workspace);
        familiar(&db, "c", Access::Workspace);
        let now = now_ms();
        let hour = Local::now().hour();
        save(&db, "a", hours("00:00", "00:00", 15, vec![]), now).unwrap();
        // Hours that are over for today, so a missed run there just moves on.
        let later = format!("{:02}:00", (hour + 2) % 24);
        let after = format!("{:02}:00", (hour + 3) % 24);
        save(&db, "b", hours(&later, &after, 15, vec![]), now).unwrap();
        save(&db, "c", Settings { enabled: false, ..hours("00:00", "00:00", 15, vec![]) }, now).unwrap();
        let next_a = get(&db, "a").unwrap().next_run_at.unwrap();
        assert!(next_a > now && next_a <= now + 15 * 60_000);
        assert_eq!(get(&db, "c").unwrap().next_run_at, None);

        // Grimoire was closed through both familiars' runs.
        db.with(|c| c.execute("UPDATE checkins SET next_run_at = ?1 WHERE agent_id IN ('a', 'b')", params![now - 3 * 3_600_000])).unwrap();
        let (run, soonest) = due(&db, now).unwrap();
        assert_eq!(run, ["a"], "only the familiar still within its hours runs, once");
        assert!(get(&db, "a").unwrap().next_run_at.unwrap() > now);
        assert!(get(&db, "b").unwrap().next_run_at.unwrap() > now);
        assert!(soonest.unwrap() > now);
        assert!(due(&db, now).unwrap().0.is_empty(), "and not again");

        // The last check-in is due right as the hours end, and the timer wakes a moment after.
        db.with(|c| c.execute("UPDATE checkins SET next_run_at = ?1 WHERE agent_id = 'b'", params![now - 1])).unwrap();
        assert_eq!(due(&db, now).unwrap().0, ["b"], "a late wake still runs it");
    }

    #[test]
    fn saving_never_runs_one() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        save(&db, "a", hours("00:00", "00:00", 15, vec![]), now_ms()).unwrap();
        assert!(due(&db, now_ms()).unwrap().0.is_empty());
    }

    #[test]
    fn unattended_turns_run_workspace_only() {
        let db = Db::open_in_memory().unwrap();
        let full = familiar(&db, "a", Access::Full);
        let clamped = clamped(full.clone());
        assert_eq!(clamped.access, Access::Workspace);
        assert_eq!(Agent { access: Access::Full, ..clamped }.id, full.id, "nothing else changes");
        assert_eq!(db.get_agent("a").unwrap().unwrap().access, Access::Full, "the familiar keeps its own access");
    }

    #[test]
    fn hears_nothing_however_it_is_written() {
        for reply in ["NOTHING", " nothing.\n", "**NOTHING**", "`NOTHING`", "\"Nothing\""] {
            assert!(is_nothing(reply), "{reply}");
        }
        for reply in ["Nothing needs you, but I updated the ledger.", "NOTHING NEW", "", "I asked you about the launch."] {
            assert!(!is_nothing(reply), "{reply}");
        }
    }

    #[test]
    fn a_nothing_check_in_leaves_no_trace() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        db.insert_message("a", "user", "Main chat", "done").unwrap();
        let visible = |db: &Db| crate::chats::list(db, "a").unwrap().len();
        let (run, chat) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        db.insert_message_in(&chat, "a", "user", "check-in prompt", "done", Some(CHECKIN_SOURCE)).unwrap();
        db.insert_message_in(&chat, "a", "assistant", "NOTHING", "done", None).unwrap();
        assert_eq!(visible(&db), 1, "the hidden chat is never in the chat list");
        let used = release(&chat);
        assert_eq!(settle(&db, &run, &chat, &Ending::Done("NOTHING".into()), &used).unwrap(), "Nothing needed you.");
        assert!(side::get(&db, &chat).unwrap().is_none(), "the hidden chat is gone");
        assert!(list(&db, "a", 20).unwrap().is_empty(), "and so is its entry");
        let main: Vec<String> = db.list_messages("a", None, 10).unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(main, ["Main chat"]);
        assert!(crate::chats::search(&db, "prompt", 10).unwrap().is_empty());
    }

    #[test]
    fn a_check_in_that_asks_is_kept_for_the_person() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        let (run, chat) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        check_lane(Some(&chat), "read_ledger").unwrap();
        check_lane(Some(&chat), "ask_person").unwrap();
        let used = release(&chat);
        assert_eq!(used, ["ask_person"]);
        // Even a NOTHING reply is kept once it put a question in the inbox.
        let note = settle(&db, &run, &chat, &Ending::Done("NOTHING".into()), &used).unwrap();
        assert_eq!(note, "Checked in: It asked you in the inbox.");
        let runs = list(&db, "a", 20).unwrap();
        assert_eq!((runs[0].status.as_str(), runs[0].chat_id.as_str()), ("done", chat.as_str()));
        assert!(side::get(&db, &chat).unwrap().is_some(), "its transcript stays");

        let (run, chat) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        let note = settle(&db, &run, &chat, &Ending::TimedOut, &release(&chat)).unwrap();
        assert!(note.contains("Ran out of time"), "{note}");
        assert_eq!(list(&db, "a", 20).unwrap().len(), 2);
    }

    #[test]
    fn check_ins_only_get_their_tools() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Full);
        let (_, chat) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        for tool in ["start_helper", "message_familiar", "ask_familiar", "vault_use", "browser_open", "create_spell", "set_theme"] {
            assert!(check_lane(Some(&chat), tool).unwrap_err().contains("A check-in can't use"), "{tool}");
        }
        for tool in ALLOWED {
            assert!(check_lane(Some(&chat), tool).is_ok(), "{tool}");
        }
        assert!(check_lane(None, "vault_use").is_ok(), "the main chat keeps every tool");
        release(&chat);
        assert!(check_lane(Some(&chat), "vault_use").is_ok(), "nothing is watched once it ends");
    }

    #[test]
    fn skips_over_budget_mid_turn_and_paused() {
        let db = Db::open_in_memory().unwrap();
        let agent = familiar(&db, "a", Access::Workspace);
        assert_eq!(skip_reason(&db, &agent, false, true, None, now_ms()), None);
        assert!(skip_reason(&db, &agent, true, true, None, now_ms()).unwrap().contains("middle of a turn"));
        let switched = Agent { provider: Provider::Ollama, ..agent.clone() };
        assert!(skip_reason(&db, &switched, false, true, None, now_ms()).unwrap().contains("Claude or Codex"));
        assert!(skip_reason(&db, &agent, false, false, None, now_ms()).unwrap().contains("tools are off"));
        let remote = Agent { host: Some("studio.local".into()), ..agent.clone() };
        assert!(skip_reason(&db, &remote, false, true, None, now_ms()).unwrap().contains("another Mac"));

        crate::budgets::set(&db, "a", Some(&crate::budgets::Budget { tokens: 100, period: crate::budgets::Period::Day })).unwrap();
        db.insert_usage("a", &Provider::Claude, "ritual", 90, 20).unwrap();
        assert!(skip_reason(&db, &agent, false, true, None, now_ms()).unwrap().contains("over its token budget"));
        crate::budgets::set(&db, "a", None).unwrap();

        // Claude's last reading is past the plan limit guard.
        let limits = json!({ "info": { "rateLimitType": "five_hour", "utilization": 0.95 }, "at": now_ms() });
        db.set_setting(crate::runtime::CLAUDE_LIMITS, &limits.to_string()).unwrap();
        assert!(skip_reason(&db, &agent, false, true, None, now_ms()).unwrap().starts_with("Check-ins are paused."));
    }

    #[test]
    fn one_check_in_per_familiar_at_a_time() {
        let first = claim("overlap-a").expect("nothing running yet");
        assert!(claim("overlap-a").is_none(), "a second one skips");
        assert!(claim("overlap-b").is_some(), "other familiars aren't held up");
        drop(first);
        assert!(claim("overlap-a").is_some(), "the next run goes once the first ends");
    }

    #[test]
    fn prompt_has_the_ledger_questions_rituals_and_drafts() {
        let db = Db::open_in_memory().unwrap();
        let agent = familiar(&db, "a", Access::Workspace);
        familiar(&db, "b", Access::Workspace);
        crate::ledger::update(&db, "a", crate::ledger::Patch { goal: Some("Ship the launch post".into()), ..Default::default() }, "you").unwrap();
        crate::inbox::call_tool(&db, "a", "ask_person", &json!({ "question": "Post on Tuesday?", "options": ["Yes", "No"], "recommended": "Yes" })).unwrap();
        crate::inbox::call_tool(&db, "b", "ask_person", &json!({ "question": "Not mine", "options": ["Yes", "No"], "recommended": "Yes" })).unwrap();
        db.insert_message_from("a", "user", "Look at it\n\nTriggered by: PR #7 opened in o/r", "done", Some("Ritual: PR watch")).unwrap();
        crate::drafts::create(&db, "a", &json!({ "channel": "email", "to": ["sam@example.com"], "subject": "Launch", "body": "Hi" })).unwrap();
        let text = prompt(&db, &agent, Local::now(), now_ms() - 3_600_000);
        assert!(text.contains("goal: Ship the launch post"), "{text}");
        assert!(text.contains("- Post on Tuesday?") && !text.contains("Not mine"), "{text}");
        assert!(text.contains("Ritual: PR watch") && text.contains("Triggered by: PR #7"), "{text}");
        assert!(text.contains("email to sam@example.com, \"Launch\" (waiting)"), "{text}");
        assert!(text.contains("reply with exactly the word NOTHING"));
    }

    #[test]
    fn reviews_a_chat_after_enough_messages() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        let chat = crate::chats::current(&db, "a").unwrap();
        assert!(chat.is_none());
        for text in ["one", "two", "three"] {
            db.insert_message("a", "user", text, "done").unwrap();
            db.insert_message("a", "assistant", "ok", "done").unwrap();
        }
        // Rituals and inbox answers aren't the person writing.
        db.insert_message_from("a", "user", "ritual", "done", Some("Ritual: x")).unwrap();
        let chat = crate::chats::current(&db, "a").unwrap().unwrap();
        assert_eq!(review_due(&db, &chat).unwrap(), None);
        let fourth = db.insert_message("a", "user", "four", "done").unwrap();
        assert_eq!(review_due(&db, &chat).unwrap(), Some(fourth.id));
        mark_reviewed(&db, &chat, fourth.id).unwrap();
        assert_eq!(review_due(&db, &chat).unwrap(), None, "it counts again from the last review");
        for text in ["5", "6", "7", "8"] {
            db.insert_message("a", "user", text, "done").unwrap();
        }
        assert!(review_due(&db, &chat).unwrap().is_some());
    }

    #[test]
    fn search_finds_only_your_own_chats_and_rooms() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        familiar(&db, "b", Access::Workspace);
        db.insert_message("a", "user", "The marmalade recipe needs Seville oranges.", "done").unwrap();
        db.insert_message("b", "user", "My marmalade secret is whisky.", "done").unwrap();
        let side = side::create(&db, "a", "a", "hidden").unwrap();
        db.insert_message_in(&side.id, "a", "assistant", "marmalade in a hidden chat", "done", None).unwrap();
        let found = search(&db, "a", "marmalade", 10).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].place.as_str(), found[0].from.as_str()), ("chat", "the person"));
        assert!(found[0].snippet.contains("Seville"));
        assert!(search(&db, "b", "seville", 10).unwrap().is_empty(), "b can't see a's chat");
        let related = related_chats(&db, "a", "marmalade", 20).unwrap();
        assert_eq!(related.len(), 1);
        assert!(related[0].snippet.contains("Seville"));

        // A room a and b were both in, and one only b was in.
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO rooms (id, title, created_at, updated_at) VALUES ('r1', 'Kitchen', 1, 1), ('r2', 'Secret', 1, 1);
                 INSERT INTO room_members (room_id, agent_id, position) VALUES ('r1', 'a', 0), ('r1', 'b', 1), ('r2', 'b', 0);
                 INSERT INTO room_messages (room_id, agent_id, name, kind, text, status, created_at) VALUES
                   ('r1', NULL, NULL, 'user', 'Who makes the best marmalade?', 'done', 5),
                   ('r1', 'b', 'B', 'reply', 'I do, with 100% oranges.', 'done', 6),
                   ('r2', 'b', 'B', 'reply', 'marmalade plans nobody else sees', 'done', 7);",
            )
        })
        .unwrap();
        let found = search(&db, "a", "marmalade", 10).unwrap();
        let rooms: Vec<(&str, &str)> = found.iter().filter(|f| f.place == "room").map(|f| (f.title.as_str(), f.from.as_str())).collect();
        assert_eq!(rooms, [("Kitchen", "the person")]);
        let percent = search(&db, "a", "100%", 10).unwrap();
        assert_eq!(percent.iter().map(|f| f.from.as_str()).collect::<Vec<_>>(), ["B"], "a % in the query is a plain character");
        assert!(search(&db, "b", "marmalade", 10).unwrap().iter().any(|f| f.title == "Secret"));
        // Older matches are still found behind many newer messages.
        db.with(|c| {
            let mut stmt = c.prepare("INSERT INTO room_messages (room_id, agent_id, name, kind, text, status, created_at) VALUES ('r1', 'b', 'B', 'reply', 'unrelated', 'done', 8)")?;
            for _ in 0..1200 {
                stmt.execute([])?;
            }
            Ok(())
        })
        .unwrap();
        assert!(search(&db, "a", "marmalade", 10).unwrap().iter().any(|f| f.place == "room"));

        assert!(search_tool(&db, "a", &json!({ "query": " -- " })).unwrap_err().contains("Give some words"));
        assert!(search_tool(&db, "a", &json!({ "query": "zebra" })).unwrap().starts_with("Nothing in your past chats"));
        let listed: Vec<Value> = serde_json::from_str(&search_tool(&db, "a", &json!({ "query": "Seville" })).unwrap()).unwrap();
        assert_eq!(listed[0]["in"], "chat");
        assert!(listed[0]["messageId"].as_i64().is_some() && listed[0]["date"].as_str().is_some());
    }

    #[test]
    fn a_restart_closes_runs_left_running() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        let (_, checkin) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        let (_, review) = begin(&db, "a", KIND_REVIEW, REVIEW_SOURCE).unwrap();
        release(&checkin);
        release(&review);
        // Neither looks like a side conversation waiting for a reply.
        assert!(side::unfinished(&db).unwrap().is_empty());
        recover(&db).unwrap();
        assert_eq!(list(&db, "a", 20).unwrap()[0].status, "interrupted");
        assert!(side::get(&db, &review).unwrap().is_none(), "a review's chat goes");
    }

    #[test]
    fn excerpts_survive_text_that_changes_length_when_lowercased() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        // İ grows and the Kelvin sign shrinks when lowercased, so byte offsets shift either way.
        db.insert_message("a", "user", "İ é İ\u{212A} and more", "done").unwrap();
        assert!(excerpt("İ é İ\u{212A}", &["é".into()]).contains('é'));
        assert_eq!(search(&db, "a", "é", 10).unwrap().len(), 1);
        assert!(db.list_agents().is_ok(), "the database is still usable");
    }

    #[test]
    fn rooms_match_whole_words_in_any_script() {
        let words = |q: &str| super::words(q);
        assert!(!has_words("A flaw appeared.", &words("law appeared")));
        assert!(has_words("CAFÉ funds arrived.", &words("café")));
        assert!(has_words("I do, with 100% oranges.", &words("100%")));
        assert!(has_words("Lisbon venue", &words("venue lis")), "the last word can be the start of one");
        assert!(!has_words("Lisbon venue", &words("ven lisbon")), "the others must be whole");
    }

    #[test]
    fn a_failed_review_runs_again_next_time() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        for text in ["1", "2", "3", "4"] {
            db.insert_message("a", "user", text, "done").unwrap();
        }
        let chat = crate::chats::current(&db, "a").unwrap().unwrap();
        let through = review_due(&db, &chat).unwrap().unwrap();
        reviewed(&db, &chat, through, &Ending::Failed("offline".into()));
        assert_eq!(review_due(&db, &chat).unwrap(), Some(through));
        reviewed(&db, &chat, through, &Ending::Done("DONE".into()));
        assert_eq!(review_due(&db, &chat).unwrap(), None);
    }

    #[test]
    fn reviews_cannot_call_tools_and_lanes_say_they_are_unattended() {
        let db = Db::open_in_memory().unwrap();
        familiar(&db, "a", Access::Workspace);
        let (_, chat) = begin(&db, "a", KIND_REVIEW, REVIEW_SOURCE).unwrap();
        for tool in ["ask_person", "draft_message", "update_ledger", "search_chats"] {
            assert!(check_lane(Some(&chat), tool).unwrap_err().contains("A memory review can't use"), "{tool}");
        }
        assert!(check_lane(Some(&chat), "remember").is_err());
        let key = side::lane_key("a", &chat);
        assert!(unattended(&key));
        assert!(is_review(&key));
        assert!(!unattended("a"), "the main chat isn't");
        assert!(!is_review("a"));
        release(&chat);
        assert!(!unattended(&key));
        assert!(!is_review(&key));

        let (_, checkin) = begin(&db, "a", KIND_CHECKIN, CHECKIN_SOURCE).unwrap();
        let checkin_key = side::lane_key("a", &checkin);
        assert!(unattended(&checkin_key));
        assert!(!is_review(&checkin_key), "ordinary check-ins are not reviews");
        release(&checkin);
    }

    fn familiar_with(db: &Db, id: &str, provider: Provider, host: Option<&str>) -> Agent {
        let agent = Agent {
            id: id.into(),
            name: id.to_uppercase(),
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
        };
        db.insert_agent(&agent).unwrap();
        agent
    }

    fn enable_reviews(db: &Db, agent_id: &str) {
        save(db, agent_id, Settings { enabled: false, review_chats: true, ..Settings::default() }, 1_000).unwrap();
    }

    fn set_msg_times(db: &Db, msg_id: i64, chat_id: &str, created_at: i64, updated_at: Option<i64>) {
        let latest = updated_at.unwrap_or(created_at).max(created_at);
        db.with(|c| {
            c.execute("UPDATE messages SET created_at = ?2, updated_at = ?3 WHERE id = ?1", params![msg_id, created_at, updated_at])?;
            c.execute("UPDATE chats SET updated_at = ?2 WHERE id = ?1", params![chat_id, latest]).map(|_| ())
        })
        .unwrap();
    }

    fn insert_turn(db: &Db, chat_id: &str, agent_id: &str, text: &str, at: i64, reply_updated_at: Option<i64>) -> i64 {
        let u = db.insert_message_in(chat_id, agent_id, "user", text, "done", None).unwrap();
        set_msg_times(db, u.id, chat_id, at, None);
        let a = db.insert_message_in(chat_id, agent_id, "assistant", "ok", "done", None).unwrap();
        set_msg_times(db, a.id, chat_id, at, reply_updated_at);
        a.id
    }

    #[test]
    fn automatic_review_triggers_after_15_min_inactivity_with_4_human_messages() {
        let db = Db::open_in_memory().unwrap();
        familiar_with(&db, "a", Provider::Claude, None);
        enable_reviews(&db, "a");
        let chat = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&chat, "s-1").unwrap();

        for i in 0..3 {
            insert_turn(&db, &chat, "a", &format!("msg {i}"), 1_000 + i * 1_000, None);
        }
        // Ritual messages do not count toward the 4 human messages.
        let ritual = db.insert_message_in(&chat, "a", "user", "morning check", "done", Some("Ritual: Morning")).unwrap();
        set_msg_times(&db, ritual.id, &chat, 5_000, None);
        assert_eq!(due_reviews(&db, 5_000 + 30 * 60_000).unwrap(), (vec![], None));

        // 4th human message; reply finishes streaming at t = 12_000 (updated_at > created_at).
        let through = insert_turn(&db, &chat, "a", "fourth", 10_000, Some(12_000));
        let expected_due = 12_000 + REVIEW_IDLE_MS;
        assert_eq!(due_reviews(&db, expected_due - 1).unwrap(), (vec![], Some(expected_due)));

        let (jobs, next) = due_reviews(&db, expected_due).unwrap();
        assert_eq!(next, None);
        assert_eq!(
            jobs,
            vec![ReviewJob {
                agent_id: "a".into(),
                prior_chat_id: chat.clone(),
                through_id: through,
                session_id: "s-1".into(),
                trigger: ReviewTrigger::Inactivity,
            }]
        );

        // Once completed, it stays clear until 4 new human messages arrive.
        reviewed_at(&db, &chat, through, &Ending::Done("DONE".into()), expected_due);
        assert_eq!(due_reviews(&db, expected_due + REVIEW_IDLE_MS).unwrap(), (vec![], None));
        for i in 0..3 {
            insert_turn(&db, &chat, "a", &format!("more {i}"), expected_due + 1_000 + i * 1_000, None);
        }
        assert_eq!(due_reviews(&db, expected_due + 30 * 60_000).unwrap(), (vec![], None));
        let through2 = insert_turn(&db, &chat, "a", "more 3", expected_due + 10_000, None);
        let (jobs, _) = due_reviews(&db, expected_due + 10_000 + REVIEW_IDLE_MS).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].through_id, through2);
    }

    #[test]
    fn automatic_review_triggers_immediately_after_20_completed_user_turns() {
        let db = Db::open_in_memory().unwrap();
        familiar_with(&db, "a", Provider::Codex, None);
        enable_reviews(&db, "a");
        let chat = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&chat, "thread-20").unwrap();

        let mut t = 10_000;
        for i in 0..19 {
            insert_turn(&db, &chat, "a", &format!("turn {i}"), t, None);
            t += 1_000;
        }
        // Failed, stopped, and ritual turns do not count toward the 20 completed user turns.
        let err_u = db.insert_message_in(&chat, "a", "user", "failed turn", "done", None).unwrap();
        set_msg_times(&db, err_u.id, &chat, t, None);
        let err_r = db.insert_message_in(&chat, "a", "error", "offline", "done", None).unwrap();
        set_msg_times(&db, err_r.id, &chat, t, None);
        t += 1_000;

        let stop_u = db.insert_message_in(&chat, "a", "user", "stopped turn", "done", None).unwrap();
        set_msg_times(&db, stop_u.id, &chat, t, None);
        let stop_r = db.insert_message_in(&chat, "a", "assistant", "partial", "stopped", None).unwrap();
        set_msg_times(&db, stop_r.id, &chat, t, None);
        t += 1_000;

        let rit_u = db.insert_message_in(&chat, "a", "user", "ritual", "done", Some("Ritual: Watch")).unwrap();
        set_msg_times(&db, rit_u.id, &chat, t, None);
        let rit_r = db.insert_message_in(&chat, "a", "assistant", "checked", "done", None).unwrap();
        set_msg_times(&db, rit_r.id, &chat, t, None);
        t += 1_000;

        // Still 19 completed turns: waits for inactivity rather than firing immediately.
        let (jobs, next) = due_reviews(&db, t).unwrap();
        assert!(jobs.is_empty());
        assert_eq!(next, Some((t - 1_000) + REVIEW_IDLE_MS));

        // 20th turn while still streaming is not counted and does not trigger yet.
        let u20 = db.insert_message_in(&chat, "a", "user", "turn 20", "done", None).unwrap();
        set_msg_times(&db, u20.id, &chat, t, None);
        let a20_part = db.insert_message_in(&chat, "a", "assistant", "thinking", "done", None).unwrap();
        set_msg_times(&db, a20_part.id, &chat, t, None);
        let tool20 = db.insert_message_in(&chat, "a", "tool", "$ ls", "done", None).unwrap();
        set_msg_times(&db, tool20.id, &chat, t, None);
        let a20 = db.insert_message_in(&chat, "a", "assistant", "working", "streaming", None).unwrap();
        set_msg_times(&db, a20.id, &chat, t, None);
        let (jobs, next) = due_reviews(&db, t).unwrap();
        assert!(jobs.is_empty(), "in-flight turn must not trigger review");
        assert_eq!(next, Some(t + BUSY_RECHECK_MS));

        // Once the 20th turn finishes, it is due immediately with 0 ms inactivity.
        db.update_message(a20.id, "all done", "done").unwrap();
        set_msg_times(&db, a20.id, &chat, t, Some(t + 500));
        let now = t + 500;
        let (jobs, next) = due_reviews(&db, now).unwrap();
        assert_eq!(next, None);
        assert_eq!(
            jobs,
            vec![ReviewJob {
                agent_id: "a".into(),
                prior_chat_id: chat,
                through_id: a20.id,
                session_id: "thread-20".into(),
                trigger: ReviewTrigger::TurnCount,
            }]
        );
    }

    #[test]
    fn automatic_reviews_require_opt_in_local_tool_provider_and_main_session() {
        let db = Db::open_in_memory().unwrap();
        let off = familiar_with(&db, "off", Provider::Claude, None);
        let remote = familiar_with(&db, "remote", Provider::Codex, Some("studio.local"));
        let local_llm = familiar_with(&db, "ollama", Provider::Ollama, None);
        let claude = familiar_with(&db, "claude", Provider::Claude, None);
        let codex = familiar_with(&db, "codex", Provider::Codex, None);

        // Opt in everyone except `off`; force-write `ollama` row to test defensive filtering too.
        enable_reviews(&db, &remote.id);
        enable_reviews(&db, &claude.id);
        enable_reviews(&db, &codex.id);
        let forced = serde_json::to_string(&Settings { review_chats: true, ..Settings::default() }).unwrap();
        db.with(|c| c.execute("INSERT INTO checkins (agent_id, settings) VALUES (?1, ?2)", params![local_llm.id, forced])).unwrap();

        for id in ["off", "remote", "ollama", "claude", "codex"] {
            let chat = crate::chats::start(&db, id).unwrap().id;
            db.set_chat_session(&chat, &format!("s-{id}")).unwrap();
            for i in 0..4 {
                insert_turn(&db, &chat, id, &format!("m{i}"), 1_000 + i * 1_000, None);
            }
        }
        // Main chat without a session and hidden side chat with a session are both ignored.
        familiar_with(&db, "fresh", Provider::Claude, None);
        enable_reviews(&db, "fresh");
        let no_session = crate::chats::start(&db, "fresh").unwrap().id;
        for i in 0..4 {
            insert_turn(&db, &no_session, "fresh", &format!("ns{i}"), 1_000 + i * 1_000, None);
        }
        let hidden_chat = side::create(&db, "claude", "claude", "side").unwrap().id;
        db.set_chat_session(&hidden_chat, "s-hidden").unwrap();
        for i in 0..4 {
            insert_turn(&db, &hidden_chat, "claude", &format!("side{i}"), 1_000 + i * 1_000, None);
        }

        let (jobs, _) = due_reviews(&db, 10_000 + REVIEW_IDLE_MS).unwrap();
        let agents: Vec<&str> = jobs.iter().map(|j| j.agent_id.as_str()).collect();
        assert_eq!(agents, ["claude", "codex"]);

        assert!(matches!(review_skip_reason(&db, &off, false, true, None, 10_000), Some(ReviewSkip::Ineligible(_))));
        assert!(matches!(review_skip_reason(&db, &remote, false, true, None, 10_000), Some(ReviewSkip::Ineligible(_))));
        assert!(matches!(review_skip_reason(&db, &local_llm, false, true, None, 10_000), Some(ReviewSkip::Ineligible(_))));
    }

    #[test]
    fn review_skip_reason_enforces_busy_tools_budget_and_plan_guard() {
        let db = Db::open_in_memory().unwrap();
        let claude = familiar_with(&db, "c", Provider::Claude, None);
        let codex = familiar_with(&db, "x", Provider::Codex, None);
        enable_reviews(&db, "c");
        enable_reviews(&db, "x");
        let now = now_ms();

        assert_eq!(review_skip_reason(&db, &claude, false, true, None, now), None);
        assert!(matches!(review_skip_reason(&db, &claude, true, true, None, now), Some(ReviewSkip::Busy(_))));
        assert!(matches!(review_skip_reason(&db, &claude, false, false, None, now), Some(ReviewSkip::Deferred(_))));

        crate::budgets::set(&db, "c", Some(&crate::budgets::Budget { tokens: 100, period: crate::budgets::Period::Day })).unwrap();
        db.insert_usage("c", &Provider::Claude, "you", 100, 1).unwrap();
        assert!(matches!(review_skip_reason(&db, &claude, false, true, None, now), Some(ReviewSkip::Deferred(r)) if r.contains("over its token budget")));
        crate::budgets::set(&db, "c", None).unwrap();

        let claude_full = json!({ "info": { "rateLimitType": "five_hour", "utilization": 0.96 }, "at": now });
        db.set_setting(crate::runtime::CLAUDE_LIMITS, &claude_full.to_string()).unwrap();
        assert!(matches!(review_skip_reason(&db, &claude, false, true, None, now), Some(ReviewSkip::Deferred(r)) if r.starts_with("Chat reviews are paused.")));
        assert_eq!(review_skip_reason(&db, &codex, false, true, None, now), None);

        let codex_full = json!({ "rateLimits": { "primary": { "usedPercent": 95, "windowDurationMins": 300 } } });
        assert!(matches!(review_skip_reason(&db, &codex, false, true, Some(&codex_full), now), Some(ReviewSkip::Deferred(r)) if r.starts_with("Chat reviews are paused.")));

        crate::budgets::save_plan_guard(&db, crate::budgets::PlanGuard { enabled: false, percent: 90 }).unwrap();
        assert_eq!(review_skip_reason(&db, &claude, false, true, None, now), None);
        assert_eq!(review_skip_reason(&db, &codex, false, true, Some(&codex_full), now), None);
    }

    #[test]
    fn failed_reviews_back_off_cap_and_reset_on_new_messages() {
        let db = Db::open_in_memory().unwrap();
        familiar_with(&db, "a", Provider::Codex, None);
        enable_reviews(&db, "a");
        let chat = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&chat, "thread-1").unwrap();
        let mut through = 0;
        for i in 0..4 {
            through = insert_turn(&db, &chat, "a", &format!("m{i}"), 1_000 + i * 1_000, None);
        }

        let mut t = 4_000 + REVIEW_IDLE_MS;
        let expected_delays = [5 * 60_000, 15 * 60_000, 30 * 60_000, 60 * 60_000];
        for delay in expected_delays {
            let (jobs, _) = due_reviews(&db, t).unwrap();
            assert_eq!(jobs.len(), 1);
            reviewed_at(&db, &chat, through, &Ending::Failed("fork failed".into()), t);
            assert_eq!(review_due(&db, &chat).unwrap(), Some(through), "failed review never marks reviewed");
            assert_eq!(due_reviews(&db, t + delay - 1).unwrap(), (vec![], Some(t + delay)));
            t += delay;
        }
        // 5th consecutive failure caps automatic retries for this through_id.
        assert_eq!(due_reviews(&db, t).unwrap().0.len(), 1);
        reviewed_at(&db, &chat, through, &Ending::Failed("still missing".into()), t);
        assert_eq!(due_reviews(&db, t + 24 * 3_600_000).unwrap(), (vec![], None));

        // New human activity resets the failure cap for the new through_id.
        let through2 = insert_turn(&db, &chat, "a", "new turn", t + 10_000, None);
        let due_at = t + 10_000 + REVIEW_IDLE_MS;
        assert_eq!(due_reviews(&db, due_at - 1).unwrap(), (vec![], Some(due_at)));
        let (jobs, _) = due_reviews(&db, due_at).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].through_id, through2);

        // Transient deferrals (budget/plan guard) do not consume failure retries.
        for step in 0..8 {
            let now = due_at + step * REVIEW_DEFER_MS;
            defer_review(&db, &chat, now + REVIEW_DEFER_MS, "paused", now).unwrap();
            assert_eq!(due_reviews(&db, now + REVIEW_DEFER_MS - 1).unwrap(), (vec![], Some(now + REVIEW_DEFER_MS)));
            assert_eq!(due_reviews(&db, now + REVIEW_DEFER_MS).unwrap().0.len(), 1);
        }
    }

    #[test]
    fn app_restart_recovers_interrupted_pending_and_elapsed_reviews() {
        let db = Db::open_in_memory().unwrap();
        familiar_with(&db, "a", Provider::Claude, None);
        familiar_with(&db, "b", Provider::Codex, None);
        enable_reviews(&db, "a");
        enable_reviews(&db, "b");

        // Chat A: left via chat switch, interrupted mid-review by app quit before 15m inactivity.
        let chat_a = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&chat_a, "sa").unwrap();
        let through_a = (0..4).map(|i| insert_turn(&db, &chat_a, "a", &format!("a{i}"), 1_000 + i * 1_000, None)).last().unwrap();
        mark_review_pending(&db, &chat_a, through_a, 5_000).unwrap();
        let (_, hidden_review) = begin(&db, "a", KIND_REVIEW, REVIEW_SOURCE).unwrap();
        release(&hidden_review);
        // Transient defer (failures == 0) is also cleared on restart so it re-checks fresh.
        defer_review(&db, &chat_a, 5_000 + REVIEW_DEFER_MS, "paused", 5_000).unwrap();

        // Chat B: had an actual failure with backoff; backoff stays intact across restart.
        let chat_b = crate::chats::start(&db, "b").unwrap().id;
        db.set_chat_session(&chat_b, "sb").unwrap();
        let through_b = (0..4).map(|i| insert_turn(&db, &chat_b, "b", &format!("b{i}"), 1_000 + i * 1_000, None)).last().unwrap();
        let fail_at = 4_000 + REVIEW_IDLE_MS;
        reviewed_at(&db, &chat_b, through_b, &Ending::Failed("offline".into()), fail_at);

        recover(&db).unwrap();
        assert!(side::get(&db, &hidden_review).unwrap().is_none(), "interrupted review chat is removed");

        // Restart 1 minute after failure: Chat A runs immediately; Chat B waits for its 5m backoff.
        let restart_at = fail_at + 60_000;
        let (jobs, next) = due_reviews(&db, restart_at).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].agent_id.as_str(), jobs[0].prior_chat_id.as_str(), jobs[0].trigger), ("a", chat_a.as_str(), ReviewTrigger::ChatSwitch));
        assert_eq!(next, Some(fail_at + 5 * 60_000));

        // Once backoff elapses, Chat B is due too.
        let (jobs, _) = due_reviews(&db, fail_at + 5 * 60_000).unwrap();
        let ids: Vec<&str> = jobs.iter().map(|j| j.prior_chat_id.as_str()).collect();
        assert!(ids.contains(&chat_a.as_str()) && ids.contains(&chat_b.as_str()));
    }

    #[test]
    fn multiple_due_chats_run_one_at_a_time_without_backfilling_the_archive() {
        let db = Db::open_in_memory().unwrap();
        familiar_with(&db, "a", Provider::Claude, None);
        enable_reviews(&db, "a");

        let c1 = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&c1, "s1").unwrap();
        let through1 = (0..4).map(|i| insert_turn(&db, &c1, "a", &format!("c1-{i}"), 1_000 + i * 1_000, None)).last().unwrap();

        let c2 = crate::chats::start(&db, "a").unwrap().id;
        db.set_chat_session(&c2, "s2").unwrap();
        let _through2 = (0..4).map(|i| insert_turn(&db, &c2, "a", &format!("c2-{i}"), 10_000 + i * 1_000, None)).last().unwrap();

        let now = 20_000 + REVIEW_IDLE_MS;
        let (active, _) = due_reviews(&db, now).unwrap();
        assert_eq!(active[0].prior_chat_id, c2, "turning on reviews must never backfill archived chats");
        mark_review_pending(&db, &c1, through1, now).unwrap();
        let (jobs, next) = due_reviews(&db, now).unwrap();
        assert_eq!(jobs.len(), 1, "at most one due review per agent at a time");
        assert_eq!(jobs[0].prior_chat_id, c1, "earlier due chat goes first");
        assert_eq!(next, None, "second already-due chat never causes a 0ms busy spin");

        // Agent-wide defer defers both due chats together.
        defer_agent_reviews(&db, "a", &c1, now + REVIEW_DEFER_MS, "budget", now).unwrap();
        assert_eq!(due_reviews(&db, now + 1).unwrap(), (vec![], Some(now + REVIEW_DEFER_MS)));

        // Completing c1 makes c2 immediately due next (once defer expires).
        reviewed_at(&db, &c1, through1, &Ending::Done("DONE".into()), now + REVIEW_DEFER_MS);
        let (jobs, _) = due_reviews(&db, now + REVIEW_DEFER_MS).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].prior_chat_id, c2);
    }
}
