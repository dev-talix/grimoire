//! Mission Control: one row for each turn queued in a familiar's main chat, kept while the turn is
//! queued or running and afterwards only when it needs the person: paused (a limit, or Grimoire closed
//! before it started) or interrupted (Grimoire closed while it ran). A turn that ends any other way
//! drops its row, since the chat already shows how it went.
//!
//! Grimoire never runs a job again on its own. At launch a queued job becomes paused and a running one
//! interrupted, and the person chooses to retry, open the chat, or clear it. The row keeps no prompt
//! of its own: what it shows is the chat message the job was queued for.

use crate::db::{now_ms, Db};
use crate::AppState;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, State};

/// Tells windows to reload Mission Control.
pub const CHANGED: &str = "jobs_changed";
const CLOSED_BEFORE_START: &str = "Grimoire closed before it started.";
const CLOSED_WHILE_RUNNING: &str = "Grimoire closed while it was working.";
/// The most spell casts Mission Control lists.
const CAST_LIMIT: i64 = 10;

/// Additive and safe to run on every launch, so it needs no schema version of its own.
pub(crate) fn ensure(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_jobs (
           message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
           state TEXT NOT NULL,
           reason TEXT,
           started_at INTEGER,
           ended_at INTEGER
         );",
    )
}

/// One turn, as Mission Control shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub message_id: i64,
    pub agent_id: String,
    pub chat_id: String,
    pub chat_title: String,
    /// Whether the chat is the one the familiar has open now.
    pub current_chat: bool,
    /// "queued", "running", "paused", or "interrupted".
    pub state: String,
    /// The message the job was queued for, as the chat shows it.
    pub text: String,
    pub source: Option<String>,
    pub has_attachments: bool,
    pub reason: Option<String>,
    pub queued_at: i64,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    /// Tool steps the turn took before it ended, so a retry can't repeat them unseen.
    pub tool_steps: i64,
}

/// A spell cast that is running, or that Grimoire stopped when it closed, found again this launch.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Cast {
    pub id: String,
    pub workflow_id: String,
    pub name: String,
    /// "running" or "stopped".
    pub state: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Mission {
    pub jobs: Vec<Job>,
    pub casts: Vec<Cast>,
}

/// A job for `message_id`, running now or waiting behind the familiar's current turn.
pub fn queue(db: &Db, message_id: i64, running: bool) -> Result<(), String> {
    let (state, started) = if running { ("running", Some(now_ms())) } else { ("queued", None) };
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO turn_jobs (message_id, state, started_at) VALUES (?1, ?2, ?3)",
            params![message_id, state, started],
        )
        .map(|_| ())
    })
}

pub fn start(db: &Db, message_id: i64) -> Result<(), String> {
    db.with(|c| {
        c.execute("UPDATE turn_jobs SET state = 'running', started_at = ?2 WHERE message_id = ?1", params![message_id, now_ms()])
            .map(|_| ())
    })
}

/// Ends a job by its message's final status: a paused message keeps its job for the person, and any
/// other ending drops it.
pub fn end(db: &Db, message_id: i64) -> Result<(), String> {
    db.with(|c| {
        let paused = c.execute(
            "UPDATE turn_jobs SET state = 'paused', ended_at = ?2
             WHERE message_id = ?1 AND EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND status = 'paused')",
            params![message_id, now_ms()],
        )?;
        if paused == 0 {
            c.execute("DELETE FROM turn_jobs WHERE message_id = ?1", params![message_id])?;
        }
        Ok(())
    })
}

/// When this launch began. Spell casts stopped since then were cut off by the last quit.
pub fn launched_at() -> i64 {
    static LAUNCHED: OnceLock<i64> = OnceLock::new();
    *LAUNCHED.get_or_init(now_ms)
}

/// Settles jobs the last launch left open, before anything can queue a new one. Returns how many.
pub fn recover(db: &Db) -> Result<usize, String> {
    recover_at(db, launched_at())
}

fn recover_at(db: &Db, now: i64) -> Result<usize, String> {
    // Results from helpers and other familiars wait for the next turn, as when a limit pauses them.
    let held: Vec<i64> = db.with(|c| {
        let mut stmt = c.prepare("SELECT id, source FROM messages WHERE role = 'user' AND status = 'queued' ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?;
        let rows: Vec<(i64, Option<String>)> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(rows.into_iter().filter(|(_, source)| crate::runtime::keeps_result(source.as_deref())).map(|(id, _)| id).collect())
    })?;
    for id in held {
        crate::runtime::hold_result(db, id)?;
    }
    // Nobody heard the reply to a call that was still open, so it goes in the chat.
    let calls: Vec<i64> = db.with(|c| {
        let mut stmt = c.prepare("SELECT m.id FROM messages m JOIN turn_jobs j ON j.message_id = m.id WHERE m.role = 'heard'")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    })?;
    for id in calls {
        crate::calls::show(db, id)?;
    }
    db.with(|c| {
        let running = c.execute(
            "UPDATE turn_jobs SET state = 'interrupted', reason = ?2, ended_at = ?1 WHERE state = 'running'",
            params![now, CLOSED_WHILE_RUNNING],
        )?;
        // Queued messages from before Mission Control have no job yet, so they get one here.
        c.execute(
            "INSERT OR IGNORE INTO turn_jobs (message_id, state) SELECT id, 'queued' FROM messages WHERE role = 'user' AND status = 'queued'",
            [],
        )?;
        let queued = c.execute(
            "UPDATE turn_jobs SET state = 'paused', reason = ?2, ended_at = ?1 WHERE state = 'queued'",
            params![now, CLOSED_BEFORE_START],
        )?;
        // The chat shows these as paused, with its own "Edit and retry".
        c.execute("UPDATE messages SET status = 'paused' WHERE role = 'user' AND status = 'queued'", [])?;
        Ok(running + queued)
    })
}

/// Everything Mission Control shows: jobs by state, then newest first, and spell casts.
pub fn list(db: &Db, launched: i64) -> Result<Mission, String> {
    let now = now_ms();
    db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT j.message_id, m.agent_id, m.chat_id, COALESCE(ch.title, ''), a.chat_id IS m.chat_id, j.state, m.text, m.source,
                    EXISTS (SELECT 1 FROM attachments t WHERE t.message_id = m.id), j.reason, m.created_at, j.started_at, j.ended_at,
                    CASE WHEN j.started_at IS NULL THEN 0 ELSE
                      (SELECT COUNT(*) FROM messages t WHERE t.chat_id = m.chat_id AND t.role = 'tool'
                         AND t.created_at >= j.started_at AND t.created_at <= COALESCE(j.ended_at, ?1)) END
             FROM turn_jobs j
             JOIN messages m ON m.id = j.message_id
             JOIN agents a ON a.id = m.agent_id
             LEFT JOIN chats ch ON ch.id = m.chat_id
             ORDER BY CASE j.state WHEN 'running' THEN 0 WHEN 'queued' THEN 1 WHEN 'interrupted' THEN 2 ELSE 3 END, j.message_id DESC",
        )?;
        let jobs = stmt
            .query_map(params![now], |r| {
                Ok(Job {
                    message_id: r.get(0)?,
                    agent_id: r.get(1)?,
                    chat_id: r.get(2)?,
                    chat_title: r.get(3)?,
                    current_chat: r.get(4)?,
                    state: r.get(5)?,
                    text: r.get(6)?,
                    source: r.get(7)?,
                    has_attachments: r.get(8)?,
                    reason: r.get(9)?,
                    queued_at: r.get(10)?,
                    started_at: r.get(11)?,
                    ended_at: r.get(12)?,
                    tool_steps: r.get(13)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // A cast that began before this launch and stopped after it began was closed by the quit.
        let mut stmt = c.prepare_cached(
            "SELECT r.id, r.workflow_id, w.name, r.state, r.started_at, r.ended_at
             FROM workflow_runs r JOIN workflows w ON w.id = r.workflow_id
             WHERE r.state = 'running' OR (r.state = 'stopped' AND r.started_at < ?1 AND r.ended_at >= ?1)
             ORDER BY r.state = 'running' DESC, r.started_at DESC LIMIT ?2",
        )?;
        let casts = stmt
            .query_map(params![launched, CAST_LIMIT], |r| {
                Ok(Cast { id: r.get(0)?, workflow_id: r.get(1)?, name: r.get(2)?, state: r.get(3)?, started_at: r.get(4)?, ended_at: r.get(5)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Mission { jobs, casts })
    })
}

/// Clears a paused or interrupted job, or all of them when `message_id` is None. A queued or running
/// job stays: stop it from its chat.
pub fn clear(db: &Db, message_id: Option<i64>) -> Result<usize, String> {
    db.with(|c| {
        c.execute(
            "DELETE FROM turn_jobs WHERE state IN ('paused', 'interrupted') AND (?1 IS NULL OR message_id = ?1)",
            params![message_id],
        )
    })
}

#[tauri::command]
pub fn mission_control(state: State<AppState>) -> Result<Mission, String> {
    list(&state.db, launched_at())
}

#[tauri::command]
pub fn clear_jobs(app: AppHandle, state: State<AppState>, message_id: Option<i64>) -> Result<(), String> {
    clear(&state.db, message_id)?;
    let _ = app.emit(CHANGED, ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Agent, Avatar, Provider};

    fn setup() -> Db {
        let db = Db::open_in_memory().unwrap();
        let agent = Agent {
            id: "a".into(),
            name: "Researcher".into(),
            provider: Provider::Codex,
            model: None,
            workspace: "/tmp".into(),
            access: Access::Workspace,
            session_id: None,
            avatar: Avatar::for_seed("a"),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        };
        db.insert_agent(&agent).unwrap();
        db
    }

    fn states(db: &Db) -> Vec<(i64, String)> {
        list(db, 0).unwrap().jobs.into_iter().map(|j| (j.message_id, j.state)).collect()
    }

    #[test]
    fn a_call_cut_off_by_quitting_shows_in_the_chat() {
        let db = setup();
        let heard = db.insert_message("a", crate::calls::HEARD, "What's on today?", "done").unwrap();
        db.insert_message_from("a", crate::calls::SPOKEN, "Two meetings.", "done", Some(&heard.id.to_string())).unwrap();
        let open = db.insert_message("a", crate::calls::HEARD, "Move the second one", "done").unwrap();
        db.insert_message_from("a", crate::calls::SPOKEN, "I'll move", "interrupted", Some(&open.id.to_string())).unwrap();
        queue(&db, heard.id, true).unwrap();
        end(&db, heard.id).unwrap();
        queue(&db, open.id, true).unwrap();
        recover_at(&db, now_ms() + 1).unwrap();
        assert_eq!(db.list_messages("a", None, 10).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>(), ["Move the second one", "I'll move"]);
        assert_eq!(states(&db), [(open.id, "interrupted".into())]);
    }

    #[test]
    fn a_turn_keeps_its_job_only_while_it_needs_the_person() {
        let db = setup();
        let done = db.insert_message("a", "user", "Summarize the notes", "done").unwrap();
        queue(&db, done.id, true).unwrap();
        let waiting = db.insert_message("a", "user", "Then draft a reply", "queued").unwrap();
        queue(&db, waiting.id, false).unwrap();
        assert_eq!(states(&db), [(done.id, "running".into()), (waiting.id, "queued".into())]);

        end(&db, done.id).unwrap();
        db.update_message(waiting.id, &waiting.text, "done").unwrap();
        start(&db, waiting.id).unwrap();
        assert_eq!(states(&db), [(waiting.id, "running".into())]);

        // A limit pauses the message, and the job stays for the person to see.
        db.update_message(waiting.id, &waiting.text, "paused").unwrap();
        end(&db, waiting.id).unwrap();
        assert_eq!(states(&db), [(waiting.id, "paused".into())]);
        assert_eq!(clear(&db, None).unwrap(), 1);
        assert!(states(&db).is_empty());
    }

    #[test]
    fn a_restart_pauses_queued_work_and_marks_running_work_interrupted_without_replaying_it() {
        let db = setup();
        let running = db.insert_message("a", "user", "Refactor the parser", "done").unwrap();
        queue(&db, running.id, true).unwrap();
        db.insert_message("a", "tool", "Edit parser.rs", "done").unwrap();
        let queued = db.insert_message("a", "user", "Run the tests", "queued").unwrap();
        queue(&db, queued.id, false).unwrap();
        // Queued before Mission Control existed, so it has no job yet.
        let legacy = db.insert_message("a", "user", "Old request", "queued").unwrap();
        let helper = db.insert_message_from("a", "user", "Tests pass", "queued", Some("Helper tests")).unwrap();

        assert_eq!(recover_at(&db, now_ms() + 1).unwrap(), 4);
        let jobs = list(&db, 0).unwrap().jobs;
        let got: Vec<(i64, &str, Option<&str>, i64)> =
            jobs.iter().map(|j| (j.message_id, j.state.as_str(), j.reason.as_deref(), j.tool_steps)).collect();
        assert_eq!(
            got,
            [
                (running.id, "interrupted", Some(CLOSED_WHILE_RUNNING), 1),
                (helper.id, "paused", Some(CLOSED_BEFORE_START), 0),
                (legacy.id, "paused", Some(CLOSED_BEFORE_START), 0),
                (queued.id, "paused", Some(CLOSED_BEFORE_START), 0),
            ]
        );
        // Nothing is left queued for a turn to pick up, and the chat shows each as paused.
        let messages = db.list_messages("a", None, 10).unwrap();
        assert!(messages.iter().all(|m| m.status != "queued"));
        assert_eq!(messages.iter().find(|m| m.id == queued.id).unwrap().status, "paused");
        // Only the helper's result waits for the next turn; the person's own requests don't resend.
        let held: Vec<String> = db.with(|c| c.prepare("SELECT text FROM pending_notes")?.query_map([], |r| r.get(0))?.collect()).unwrap();
        assert_eq!(held, ["Tests pass"]);
        // A second launch finds nothing new to settle.
        assert_eq!(recover_at(&db, now_ms() + 2).unwrap(), 0);
    }

    #[test]
    fn a_job_shows_the_chat_message_and_goes_with_it() {
        let db = setup();
        let message = db.insert_message_from("a", "user", "Morning summary", "done", Some("Ritual: Morning")).unwrap();
        queue(&db, message.id, true).unwrap();
        let job = list(&db, 0).unwrap().jobs.remove(0);
        assert_eq!((job.text.as_str(), job.source.as_deref(), job.current_chat, job.has_attachments), ("Morning summary", Some("Ritual: Morning"), true, false));
        // Clearing leaves a running job alone.
        assert_eq!(clear(&db, Some(message.id)).unwrap(), 0);
        db.with(|c| c.execute("DELETE FROM messages WHERE id = ?1", [message.id])).unwrap();
        assert!(states(&db).is_empty());
    }

    #[test]
    fn lists_running_casts_and_casts_the_last_quit_stopped() {
        let db = setup();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO workflows (id, name, steps, created_at) VALUES ('w', 'Review', '[]', 1);
                 INSERT INTO workflow_runs (id, workflow_id, input, state, started_at, ended_at) VALUES
                   ('live', 'w', '', 'running', 50, NULL),
                   ('cut', 'w', '', 'stopped', 40, 120),
                   ('old', 'w', '', 'stopped', 10, 20),
                   ('later', 'w', '', 'stopped', 150, 160);",
            )
        })
        .unwrap();
        let ids: Vec<String> = list(&db, 100).unwrap().casts.into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["live", "cut"]);
    }
}
