//! Chief of staff: one familiar the person picks to take a goal, see who can help, hand pieces to the
//! familiars the person allowed, check what comes back, and give one consolidated reply.
//!
//! The person sets the chief's autonomy:
//! - `plan`: the chief only plans. It can't hand work to anyone, not even with ask_familiar.
//! - `ask`: every handoff waits for the person's OK.
//! - `auto`: it hands work to allowed familiars without asking, up to a cap per goal.
//!
//! Handoffs go through `delegation::run`, so the who-can-ask setting, its approval prompt, chain limits,
//! and every worker's own access and approvals still apply. The chief never changes anyone's access.
//! Each save of the settings issues a new grant; a goal started under an older grant stops (fails
//! closed) the next time the chief acts on it.

use crate::approvals::{self, Decision};
use crate::db::{now_ms, Agent, Db};
use crate::AppState;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};

pub const TOOL_NAMES: [&str; 7] = ["chief_roster", "chief_start_goal", "chief_delegate", "chief_progress", "chief_verify", "chief_finish", "route_to_chief"];
/// Tells windows a goal, its tasks, or the settings changed.
pub const CHANGED: &str = "chief_changed";
/// The source label on messages the chief gets about a goal.
pub const SOURCE: &str = "Chief of staff: ";
/// The most handoffs the person can allow per goal.
pub const MAX_HANDOFFS: u32 = 12;
const GOAL_MAX: usize = 4000;
/// How many goals one familiar can route to the chief in `delegation::WINDOW`.
const MAX_ROUTED: usize = 5;
const NOT_A_RUN: &str = "There's no goal with that run id. Use the id from chief_start_goal or the goal's first message.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Autonomy {
    Plan,
    Ask,
    Auto,
}

impl Autonomy {
    fn as_str(self) -> &'static str {
        match self {
            Autonomy::Plan => "plan",
            Autonomy::Ask => "ask",
            Autonomy::Auto => "auto",
        }
    }

    fn parse(text: &str) -> Option<Autonomy> {
        match text {
            "plan" => Some(Autonomy::Plan),
            "ask" => Some(Autonomy::Ask),
            "auto" => Some(Autonomy::Auto),
            _ => None,
        }
    }

    /// What the chief may do, in the words the chief and the person both see.
    pub fn scope(self) -> &'static str {
        match self {
            Autonomy::Plan => "Plan only: you can see who's available and propose who should do what, but you can't hand work to anyone.",
            Autonomy::Ask => "Ask first: you can hand work to the allowed familiars, and the person approves each handoff before it goes.",
            Autonomy::Auto => "Within limits: you can hand work to the allowed familiars without asking, up to the cap per goal.",
        }
    }
}

/// The person's chief of staff settings. `grant_id` changes on every save that changes anything.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub agent_id: String,
    pub autonomy: Autonomy,
    /// The familiars the chief may hand work to.
    pub workers: Vec<String>,
    pub max_handoffs: u32,
    pub grant_id: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigInput {
    /// None or empty turns the chief of staff off.
    pub agent_id: Option<String>,
    pub autonomy: Autonomy,
    #[serde(default)]
    pub workers: Vec<String>,
    pub max_handoffs: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub chief_id: String,
    pub goal: String,
    /// "panel", "chat", or the id of the familiar that routed it.
    pub origin: String,
    /// "planning", "working", "done", "failed", "cancelled", or "stale".
    pub status: String,
    pub reply: Option<String>,
    /// Why it stopped, when it didn't finish.
    pub note: Option<String>,
    pub autonomy: Autonomy,
    #[serde(skip)]
    pub grant_id: String,
    /// The chat the routing familiar sent from, where the reply goes back.
    #[serde(skip)]
    pub home: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub run_id: String,
    pub worker_id: String,
    pub worker_name: String,
    pub task: String,
    /// "approval", "running", "done", "late", "failed", "denied", or "interrupted".
    pub status: String,
    pub result: Option<String>,
    /// "pass" or "fail" once the chief checked the result.
    pub verdict: Option<String>,
    pub check_note: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub text: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    #[serde(flatten)]
    pub run: Run,
    pub tasks: Vec<Task>,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub config: Option<Config>,
    pub runs: Vec<RunView>,
}

// ---------- Storage ----------

/// Creates the tables when they're missing, and marks handoffs the last launch left mid-flight as
/// interrupted. Safe to run on every launch.
pub fn init(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS chief_config (
               id INTEGER PRIMARY KEY CHECK (id = 1),
               agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
               autonomy TEXT NOT NULL,
               workers TEXT NOT NULL,
               max_handoffs INTEGER NOT NULL,
               grant_id TEXT NOT NULL,
               updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS chief_runs (
               id TEXT PRIMARY KEY,
               chief_id TEXT NOT NULL,
               grant_id TEXT NOT NULL,
               autonomy TEXT NOT NULL,
               goal TEXT NOT NULL,
               origin TEXT NOT NULL,
               home TEXT,
               status TEXT NOT NULL,
               reply TEXT,
               note TEXT,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS chief_runs_by_time ON chief_runs(created_at);
             CREATE TABLE IF NOT EXISTS chief_tasks (
               id TEXT PRIMARY KEY,
               run_id TEXT NOT NULL REFERENCES chief_runs(id) ON DELETE CASCADE,
               worker_id TEXT NOT NULL,
               worker_name TEXT NOT NULL,
               task TEXT NOT NULL,
               status TEXT NOT NULL,
               result TEXT,
               verdict TEXT,
               check_note TEXT,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS chief_tasks_by_run ON chief_tasks(run_id, created_at);
             CREATE TABLE IF NOT EXISTS chief_events (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               run_id TEXT NOT NULL REFERENCES chief_runs(id) ON DELETE CASCADE,
               text TEXT NOT NULL,
               at INTEGER NOT NULL
             );
             UPDATE chief_tasks SET status = 'interrupted', result = COALESCE(result, 'Grimoire quit before this came back.')
               WHERE status IN ('approval', 'running');",
        )
    })
}

/// The settings, or None when nobody is chief. Settings it can't read are an error, so every check
/// that depends on them refuses instead of guessing.
pub fn load(db: &Db) -> Result<Option<Config>, String> {
    let row = db.with(|c| {
        c.query_row("SELECT agent_id, autonomy, workers, max_handoffs, grant_id, updated_at FROM chief_config WHERE id = 1", [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?))
        })
        .optional()
    })?;
    let Some((agent_id, autonomy, workers, max, grant_id, updated_at)) = row else { return Ok(None) };
    let unreadable = || "Grimoire can't read the chief of staff settings, so the chief can't act. Save them again in Chief of staff.".to_string();
    let autonomy = Autonomy::parse(&autonomy).ok_or_else(unreadable)?;
    let workers: Vec<String> = serde_json::from_str(&workers).map_err(|_| unreadable())?;
    let max_handoffs = u32::try_from(max).ok().filter(|m| (1..=MAX_HANDOFFS).contains(m)).ok_or_else(unreadable)?;
    Ok(Some(Config { agent_id, autonomy, workers, max_handoffs, grant_id, updated_at }))
}

/// Saves the settings. A change issues a new grant and stops every goal still running under the old one.
pub fn save(db: &Db, input: ConfigInput) -> Result<Option<Config>, String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let current = load(db).ok().flatten();
    let Some(agent_id) = input.agent_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) else {
        db.with(|c| c.execute("DELETE FROM chief_config", []))?;
        stop_active(db, None, "The person turned the chief of staff off.")?;
        return Ok(None);
    };
    let agents = db.list_agents()?;
    let chief = agents.iter().find(|a| a.id == agent_id).ok_or("That familiar no longer exists.")?;
    if !can_use_tools(chief) {
        return Err(format!("{} can't be chief of staff: it needs Grimoire's tools, which only familiars on this Mac with a CLI provider have.", chief.name));
    }
    if !(1..=MAX_HANDOFFS).contains(&input.max_handoffs) {
        return Err(format!("Allow between 1 and {MAX_HANDOFFS} handoffs per goal."));
    }
    let mut workers: Vec<String> = Vec::new();
    for id in input.workers.iter().map(|w| w.trim()) {
        if id == chief.id {
            return Err(format!("{} is the chief, so it can't also be one of its workers.", chief.name));
        }
        if !agents.iter().any(|a| a.id == id) {
            return Err("One of the chosen workers no longer exists, or lives on a linked Mac. Pick familiars on this Mac.".into());
        }
        if !workers.iter().any(|w| w == id) {
            workers.push(id.to_string());
        }
    }
    if let Some(current) =
        current.filter(|c| c.agent_id == chief.id && c.autonomy == input.autonomy && c.workers == workers && c.max_handoffs == input.max_handoffs)
    {
        return Ok(Some(current));
    }
    let config = Config {
        agent_id: chief.id.clone(),
        autonomy: input.autonomy,
        workers,
        max_handoffs: input.max_handoffs,
        grant_id: uuid::Uuid::new_v4().to_string(),
        updated_at: now_ms(),
    };
    let workers_json = serde_json::to_string(&config.workers).map_err(|e| e.to_string())?;
    db.with(|c| {
        c.execute(
            "INSERT INTO chief_config (id, agent_id, autonomy, workers, max_handoffs, grant_id, updated_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET agent_id = ?1, autonomy = ?2, workers = ?3, max_handoffs = ?4, grant_id = ?5, updated_at = ?6",
            params![config.agent_id, config.autonomy.as_str(), workers_json, config.max_handoffs, config.grant_id, config.updated_at],
        )
    })?;
    stop_active(db, Some(&config.grant_id), "The chief of staff settings changed after this goal started. Start it again to use the new settings.")?;
    Ok(Some(config))
}

/// Whether a familiar can call Grimoire's tools at all: on this Mac, with a CLI provider.
fn can_use_tools(agent: &Agent) -> bool {
    agent.host.is_none() && !agent.provider.text_only()
}

/// Marks goals still running under any grant but `keep` as stale.
fn stop_active(db: &Db, keep: Option<&str>, why: &str) -> Result<usize, String> {
    db.with(|c| {
        c.execute(
            "UPDATE chief_runs SET status = 'stale', note = ?2, updated_at = ?3 WHERE status IN ('planning', 'working') AND grant_id IS NOT ?1",
            params![keep, why, now_ms()],
        )
    })
}

const RUN_COLUMNS: &str = "id, chief_id, goal, origin, status, reply, note, autonomy, grant_id, home, created_at, updated_at";

fn row_to_run(r: &rusqlite::Row) -> rusqlite::Result<Run> {
    let autonomy: String = r.get(7)?;
    Ok(Run {
        id: r.get(0)?,
        chief_id: r.get(1)?,
        goal: r.get(2)?,
        origin: r.get(3)?,
        status: r.get(4)?,
        reply: r.get(5)?,
        note: r.get(6)?,
        // An unknown level reads as the narrowest, and its grant check fails anyway.
        autonomy: Autonomy::parse(&autonomy).unwrap_or(Autonomy::Plan),
        grant_id: r.get(8)?,
        home: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

pub fn get_run(db: &Db, id: &str) -> Result<Option<Run>, String> {
    db.with(|c| c.query_row(&format!("SELECT {RUN_COLUMNS} FROM chief_runs WHERE id = ?1"), params![id.trim()], row_to_run).optional())
}

const TASK_COLUMNS: &str = "id, run_id, worker_id, worker_name, task, status, result, verdict, check_note, created_at, updated_at";

fn row_to_task(r: &rusqlite::Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        run_id: r.get(1)?,
        worker_id: r.get(2)?,
        worker_name: r.get(3)?,
        task: r.get(4)?,
        status: r.get(5)?,
        result: r.get(6)?,
        verdict: r.get(7)?,
        check_note: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

pub fn tasks(db: &Db, run_id: &str) -> Result<Vec<Task>, String> {
    db.with(|c| {
        let mut stmt = c.prepare_cached(&format!("SELECT {TASK_COLUMNS} FROM chief_tasks WHERE run_id = ?1 ORDER BY created_at, rowid"))?;
        let rows = stmt.query_map(params![run_id], row_to_task)?;
        rows.collect()
    })
}

fn get_task(db: &Db, id: &str) -> Result<Option<Task>, String> {
    db.with(|c| c.query_row(&format!("SELECT {TASK_COLUMNS} FROM chief_tasks WHERE id = ?1"), params![id.trim()], row_to_task).optional())
}

fn events(db: &Db, run_id: &str) -> Result<Vec<Event>, String> {
    db.with(|c| {
        let mut stmt = c.prepare_cached("SELECT text, at FROM chief_events WHERE run_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![run_id], |r| Ok(Event { text: r.get(0)?, at: r.get(1)? }))?;
        rows.collect()
    })
}

fn log(db: &Db, run_id: &str, text: &str) -> Result<(), String> {
    db.with(|c| {
        c.execute("INSERT INTO chief_events (run_id, text, at) VALUES (?1, ?2, ?3)", params![run_id, text, now_ms()])?;
        c.execute("UPDATE chief_runs SET updated_at = ?2 WHERE id = ?1", params![run_id, now_ms()])
    })
    .map(|_| ())
}

fn set_run(db: &Db, id: &str, status: &str, reply: Option<&str>, note: Option<&str>) -> Result<(), String> {
    db.with(|c| {
        c.execute(
            "UPDATE chief_runs SET status = ?2, reply = COALESCE(?3, reply), note = COALESCE(?4, note), updated_at = ?5 WHERE id = ?1 AND status IN ('planning', 'working')",
            params![id, status, reply, note, now_ms()],
        )
    })
    .and_then(|n| if n == 1 { Ok(()) } else { Err("This goal already ended.".into()) })
}

fn set_task(db: &Db, id: &str, status: &str, result: Option<&str>) -> Result<(), String> {
    db.with(|c| {
        c.execute("UPDATE chief_tasks SET status = ?2, result = COALESCE(?3, result), updated_at = ?4 WHERE id = ?1", params![id, status, result, now_ms()])
    })
    .map(|_| ())
}

/// The latest goals, newest first, with their tasks and progress notes.
pub fn overview(db: &Db, limit: i64) -> Result<Overview, String> {
    let runs = db.with(|c| {
        let mut stmt = c.prepare_cached(&format!("SELECT {RUN_COLUMNS} FROM chief_runs ORDER BY created_at DESC, rowid DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![limit], row_to_run)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let runs = runs.into_iter().map(|run| Ok(RunView { tasks: tasks(db, &run.id)?, events: events(db, &run.id)?, run })).collect::<Result<Vec<_>, String>>()?;
    Ok(Overview { config: load(db)?, runs })
}

// ---------- Rules ----------

fn is_active(status: &str) -> bool {
    matches!(status, "planning" | "working")
}

/// Opens a goal for the chief. `origin` is "panel", "chat", or the familiar that routed it.
pub fn open_run(db: &Db, goal: &str, origin: &str, home: Option<&str>) -> Result<(Config, Run), String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let config = load(db)?.ok_or("Nobody is chief of staff. Pick one in Chief of staff first.")?;
    let goal = goal.trim();
    if goal.is_empty() {
        return Err("Write the goal first.".into());
    }
    if goal.chars().count() > GOAL_MAX {
        return Err(format!("Keep the goal under {GOAL_MAX} characters, and let the chief ask for details."));
    }
    // It may have switched to a provider without tools since it was picked.
    if let Some(chief) = db.get_agent(&config.agent_id)?.filter(|a| !can_use_tools(a)) {
        return Err(format!("{} can't lead a goal on its current provider, which has no tools. Change its provider or pick another chief of staff.", chief.name));
    }
    let now = now_ms();
    let run = Run {
        id: uuid::Uuid::new_v4().to_string(),
        chief_id: config.agent_id.clone(),
        goal: goal.to_string(),
        origin: origin.to_string(),
        status: "planning".into(),
        reply: None,
        note: None,
        autonomy: config.autonomy,
        grant_id: config.grant_id.clone(),
        home: home.map(String::from),
        created_at: now,
        updated_at: now,
    };
    db.with(|c| {
        c.execute(
            &format!("INSERT INTO chief_runs ({RUN_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6, ?7, ?8, ?9, ?9)"),
            params![run.id, run.chief_id, run.goal, run.origin, run.status, run.autonomy.as_str(), run.grant_id, run.home, now],
        )
    })?;
    Ok((config, run))
}

/// The settings and goal `chief` may act on now. Refuses when `chief` isn't the chief, the goal ended,
/// or the settings changed since it started, which also marks it stale.
fn live(db: &Db, chief: &str, run_id: &str) -> Result<(Config, Run), String> {
    let config = load(db)?.ok_or("Nobody is chief of staff any more, so this goal stopped.")?;
    let run = get_run(db, run_id)?.ok_or(NOT_A_RUN)?;
    if config.agent_id != chief || run.chief_id != chief {
        return Err("Only the chief of staff who started this goal can work on it.".into());
    }
    if !is_active(&run.status) {
        return Err(format!("This goal already ended ({}). Start a new one if there's more to do.", run.status));
    }
    if run.grant_id != config.grant_id {
        let why = "The chief of staff settings changed after this goal started. Start it again to use the new settings.";
        set_run(db, &run.id, "stale", None, Some(why))?;
        return Err(format!("{why} Tell the person, and don't hand off any more of it."));
    }
    Ok((config, run))
}

/// Starting handoffs one at a time keeps the cap per goal honest when calls arrive together.
static STARTING: Mutex<()> = Mutex::new(());

/// A handoff that passed the chief's rules, saved as a task.
#[derive(Debug)]
pub struct Handoff {
    pub config: Config,
    pub run: Run,
    pub worker: Agent,
    pub task: Task,
}

/// Checks `chief_delegate` against the autonomy, the allowed workers, the cap, and the grant, then
/// saves the task. Existing delegation rules run after this, in `delegation::run`.
pub fn authorize(db: &Db, chief: &str, run_id: &str, worker: &str, task: &str) -> Result<Handoff, String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let (config, run) = live(db, chief, run_id)?;
    if config.autonomy == Autonomy::Plan {
        return Err("Your autonomy is plan only, so you can't hand work to anyone. Propose a plan in chief_finish instead.".into());
    }
    let task = task.trim();
    if task.is_empty() {
        return Err("Write the task to hand off.".into());
    }
    let agents = db.list_agents()?;
    let target = crate::tools::resolve_agent(&agents, worker)?;
    if target.id == chief {
        return Err("You can't hand a task to yourself. Do it yourself, or pick a worker from chief_roster.".into());
    }
    if !config.workers.contains(&target.id) {
        return Err(format!("The person hasn't allowed you to hand work to {}. Use chief_roster to see who you can use.", target.name));
    }
    let used = tasks(db, &run.id)?.len();
    if used >= config.max_handoffs as usize {
        return Err(format!("This goal already used its {} handoffs, the person's cap. Finish with what you have.", config.max_handoffs));
    }
    let now = now_ms();
    let status = if config.autonomy == Autonomy::Ask { "approval" } else { "running" };
    let saved = Task {
        id: uuid::Uuid::new_v4().to_string(),
        run_id: run.id.clone(),
        worker_id: target.id.clone(),
        worker_name: target.name.clone(),
        task: task.to_string(),
        status: status.into(),
        result: None,
        verdict: None,
        check_note: None,
        created_at: now,
        updated_at: now,
    };
    db.with(|c| {
        c.execute(
            &format!("INSERT INTO chief_tasks ({TASK_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, NULL, ?7, ?7)"),
            params![saved.id, saved.run_id, saved.worker_id, saved.worker_name, saved.task, saved.status, now],
        )?;
        c.execute("UPDATE chief_runs SET status = 'working', updated_at = ?2 WHERE id = ?1 AND status = 'planning'", params![run.id, now])
    })?;
    log(db, &run.id, &format!("Handed {} a task: {}", target.name, short(task, 160)))?;
    Ok(Handoff { config, run, worker: target.clone(), task: saved })
}

/// Records the chief's check of a task's result. A task that came back late takes its result here.
pub fn verify(db: &Db, chief: &str, task_id: &str, verdict: &str, note: &str, result: Option<&str>) -> Result<Task, String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let task = get_task(db, task_id)?.ok_or("There's no task with that id. Use the id chief_delegate returned.")?;
    live(db, chief, &task.run_id)?;
    let verdict = match verdict.trim().to_ascii_lowercase().as_str() {
        "pass" => "pass",
        "fail" => "fail",
        _ => return Err("Set verdict to pass or fail.".into()),
    };
    let note = note.trim();
    if note.is_empty() {
        return Err("Say how you checked the result in note.".into());
    }
    let result = result.map(str::trim).filter(|r| !r.is_empty());
    let status = match (task.status.as_str(), result) {
        ("done", _) => "done",
        ("late", Some(_)) => "done",
        ("late", None) if verdict == "fail" => "late",
        ("late", None) => return Err("That task's reply came late. Pass its reply as result to check it, or record a fail.".into()),
        (other, _) => return Err(format!("That task is {other}, so there's no result to check.")),
    };
    db.with(|c| {
        c.execute(
            "UPDATE chief_tasks SET status = ?2, result = COALESCE(?3, result), verdict = ?4, check_note = ?5, updated_at = ?6 WHERE id = ?1",
            params![task.id, status, result, verdict, note, now_ms()],
        )
    })?;
    log(db, &task.run_id, &format!("Checked {}'s result: {verdict}. {}", task.worker_name, short(note, 160)))?;
    get_task(db, &task.id)?.ok_or_else(|| "That task is gone.".to_string())
}

/// Ends a goal with the chief's one consolidated reply. Every result that came back must be checked first.
pub fn finish(db: &Db, chief: &str, run_id: &str, reply: &str) -> Result<Run, String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let (_, run) = live(db, chief, run_id)?;
    let reply = reply.trim();
    if reply.is_empty() {
        return Err("Write the consolidated reply.".into());
    }
    let tasks = tasks(db, &run.id)?;
    if let Some(open) = tasks.iter().find(|t| matches!(t.status.as_str(), "approval" | "running")) {
        return Err(format!("{} is still working on a task. Wait for it before you finish.", open.worker_name));
    }
    if let Some(unchecked) = tasks.iter().find(|t| matches!(t.status.as_str(), "done" | "late") && t.verdict.is_none()) {
        return Err(format!("Check {}'s result with chief_verify (task {}) before you finish.", unchecked.worker_name, unchecked.id));
    }
    set_run(db, &run.id, "done", Some(reply), None)?;
    log(db, &run.id, "Finished with a consolidated reply.")?;
    get_run(db, &run.id)?.ok_or_else(|| "That goal is gone.".to_string())
}

/// Stops a goal from the person's side. Handoffs already out finish, but the chief can't act on it again.
pub fn cancel(db: &Db, run_id: &str) -> Result<(), String> {
    let _starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let run = get_run(db, run_id)?.ok_or(NOT_A_RUN)?;
    if !is_active(&run.status) {
        return Ok(());
    }
    set_run(db, &run.id, "cancelled", None, Some("You stopped this goal."))?;
    log(db, &run.id, "Stopped by the person.")
}

/// Refuses ordinary `ask_familiar` and `message_familiar` calls that would let the chief get around its
/// autonomy. Other familiars pass. Unreadable settings refuse everyone, since the chief can't be told apart.
pub fn check_delegation(db: &Db, caller: &str, tool: &str, _arguments: &Value) -> Result<(), String> {
    if tool != "ask_familiar" && tool != "message_familiar" {
        return Ok(());
    }
    let (familiar, _) = crate::side::split(caller);
    let Some(config) = load(db)? else { return Ok(()) };
    if config.agent_id != familiar {
        return Ok(());
    }
    match config.autonomy {
        Autonomy::Plan => {
            Err(format!("You're the person's chief of staff with plan-only autonomy, so you can't use {tool}. Propose who should do what instead."))
        }
        Autonomy::Ask => Err(format!("You're the person's chief of staff, and the person approves each handoff. Use chief_delegate instead of {tool}.")),
        Autonomy::Auto => Err(format!("Use chief_delegate instead of {tool} so this handoff counts toward the goal's limit.")),
    }
}

// ---------- Text ----------

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", flat[..at].trim_end()),
        None => flat,
    }
}

/// The message that hands a goal to the chief in its main chat.
pub fn brief(run: &Run, from: &str) -> String {
    let steps = match run.autonomy {
        Autonomy::Plan => "Then propose a plan: who should do what, and why. You can't hand work off at this level.",
        Autonomy::Ask | Autonomy::Auto => {
            "Hand each piece to one allowed familiar with chief_delegate, and note where things stand with chief_progress. \
             Check every result that comes back and record it with chief_verify."
        }
    };
    format!(
        "Goal from {from} for you as chief of staff (run {id}):\n\n{goal}\n\nYour autonomy: {scope}\n\n\
         Call chief_roster with run {id} to see who's available, what they're good at, and how busy they are. {steps} \
         End with chief_finish (run {id}) and one consolidated reply, then give the same reply here.",
        id = run.id,
        goal = run.goal,
        scope = run.autonomy.scope(),
    )
}

/// The message a worker gets for its part of a goal.
fn worker_brief(chief: &str, goal: &str, task: &str) -> String {
    format!(
        "{chief}, the person's chief of staff, is coordinating this goal:\n{goal}\n\nYour part:\n{task}\n\n\
         Work with your usual access and approvals. Reply with the result and how you checked it."
    )
}

/// `chief_roster`: who the chief can use, what each is good at, and how busy each is.
fn roster(db: &Db, config: &Config, run: Option<&Run>, busy: &[String]) -> Result<Value, String> {
    let agents = db.list_agents()?;
    let skills = crate::skills::links(db)?;
    let open_handoffs = crate::handoffs::list(db, 200)?;
    let chief_tasks: Vec<(String, String)> = db.with(|c| {
        let mut stmt = c.prepare_cached("SELECT worker_id, status FROM chief_tasks WHERE status IN ('approval', 'running')")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    })?;
    let workers: Vec<Value> = config
        .workers
        .iter()
        .map(|id| match agents.iter().find(|a| &a.id == id) {
            None => json!({ "id": id, "missing": true, "note": "This familiar was deleted, so you can't use it." }),
            Some(a) => {
                let helpers = crate::helpers::list(db, &a.id, 50).map(|h| h.iter().filter(|h| h.status == "running").count()).unwrap_or(0);
                let handoffs = open_handoffs
                    .iter()
                    .filter(|h| h.to_id == a.id && h.status != crate::handoffs::Status::Done && h.status != crate::handoffs::Status::Failed)
                    .count();
                let chief = chief_tasks.iter().filter(|(w, _)| w == &a.id).count();
                let in_main = busy.contains(&a.id);
                json!({
                    "id": a.id,
                    "name": a.name,
                    "provider": a.provider,
                    "model": a.active_model.as_deref().or(a.model.as_deref()).unwrap_or("default"),
                    "where": a.host.as_deref().map_or_else(|| "this Mac".to_string(), |h| format!("over SSH on {h}")),
                    "skills": skills.iter().filter(|(_, agent)| agent == &a.id).map(|(s, _)| s.clone()).collect::<Vec<_>>(),
                    "workload": {
                        "busyInMainChat": in_main,
                        "runningHelpers": helpers,
                        "openHandoffs": handoffs,
                        "yourOpenTasks": chief,
                    },
                    "available": !in_main && helpers == 0 && handoffs == 0,
                })
            }
        })
        .collect();
    let mut out = json!({ "autonomy": config.autonomy, "scope": config.autonomy.scope(), "workers": workers });
    if let Some(run) = run {
        let used = tasks(db, &run.id)?.len();
        out["run"] = json!({ "id": run.id, "goal": run.goal, "handoffsLeft": (config.max_handoffs as usize).saturating_sub(used) });
    }
    Ok(out)
}

// ---------- Tools ----------

/// The tools `caller` sees: the chief tools for the chief, `route_to_chief` for other familiars here,
/// and nothing in side conversations or when nobody is chief.
pub fn definitions(db: &Db, caller: &str) -> Vec<Value> {
    let (familiar, lane) = crate::side::split(caller);
    let Some(config) = load(db).ok().flatten().filter(|_| lane.is_none()) else { return Vec::new() };
    let run = json!({ "type": "string", "description": "The goal's run id, from its first message or chief_start_goal." });
    if config.agent_id != familiar {
        let local = db.get_agent(familiar).ok().flatten().is_some_and(|a| a.host.is_none());
        if !local {
            return Vec::new();
        }
        return vec![json!({
            "name": "route_to_chief",
            "description": "Hand a goal to the person's chief of staff, who coordinates other familiars on it and sends you one consolidated reply as a new message. Use it for work that spans several familiars; ask_familiar is better for a single question.",
            "inputSchema": { "type": "object", "properties": { "goal": { "type": "string", "description": "The goal, with what the chief needs to know. It doesn't see your chat." } }, "required": ["goal"] }
        })];
    }
    let mut list = vec![
        json!({
            "name": "chief_roster",
            "description": format!("As chief of staff, list the familiars you may hand work to, with their skills, workload, and whether they're free, plus your autonomy. {}", config.autonomy.scope()),
            "inputSchema": { "type": "object", "properties": { "run": run.clone() } }
        }),
        json!({
            "name": "chief_start_goal",
            "description": "Open a goal when the person gives you one in this chat, so its handoffs, checks, and reply are tracked in Grimoire's Chief of staff page. Returns the run id the other chief tools take.",
            "inputSchema": { "type": "object", "properties": { "goal": { "type": "string" } }, "required": ["goal"] }
        }),
        json!({
            "name": "chief_progress",
            "description": "Note where a goal stands, for the person's Chief of staff page.",
            "inputSchema": { "type": "object", "properties": { "run": run.clone(), "note": { "type": "string" } }, "required": ["run", "note"] }
        }),
        json!({
            "name": "chief_verify",
            "description": "Record your check of a worker's result: pass or fail, and how you checked. Every result that came back needs one before chief_finish. For a reply that came late as a new message, pass it as result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "The task id chief_delegate returned." },
                    "verdict": { "type": "string", "enum": ["pass", "fail"] },
                    "note": { "type": "string", "description": "How you checked it." },
                    "result": { "type": "string", "description": "Only for a late reply: the reply itself." }
                },
                "required": ["task", "verdict", "note"]
            }
        }),
        json!({
            "name": "chief_finish",
            "description": "End a goal with one consolidated reply for the person: what got done, by whom, what you checked, and what's left. It goes back to whoever gave you the goal.",
            "inputSchema": { "type": "object", "properties": { "run": run.clone(), "reply": { "type": "string" } }, "required": ["run", "reply"] }
        }),
    ];
    if config.autonomy != Autonomy::Plan {
        let ask = if config.autonomy == Autonomy::Ask { " The person approves each handoff first." } else { "" };
        list.insert(2, json!({
            "name": "chief_delegate",
            "description": format!(
                "Hand one piece of a goal to an allowed familiar and wait up to 10 minutes for its result. It works with its own access and approvals, in a side conversation the person can open.{ask} At most {} handoffs per goal.",
                config.max_handoffs
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "run": run,
                    "worker": { "type": "string", "description": "Familiar id or exact name, from chief_roster." },
                    "task": { "type": "string", "description": "What it should do, with everything it needs. It doesn't see your chat." }
                },
                "required": ["run", "worker", "task"]
            }
        }));
    }
    list
}

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default()
}

static ROUTED: LazyLock<crate::delegation::Limiter> = LazyLock::new(Default::default);

/// Runs one chief tool for the familiar `caller`, from its main chat.
pub async fn call(ctx: &crate::tools::Context, caller: &str, tool: &str, args: Value) -> Result<String, String> {
    let (familiar, lane) = crate::side::split(caller);
    if lane.is_some() {
        return Err("Chief of staff tools work only in a familiar's main chat.".into());
    }
    let db = &ctx.db;
    let result = match tool {
        "route_to_chief" => route(ctx, familiar, arg(&args, "goal")).await,
        _ if TOOL_NAMES.contains(&tool) => {
            let config = load(db)?.ok_or("Nobody is chief of staff right now.")?;
            if config.agent_id != familiar {
                return Err(format!("Only the chief of staff can use {tool}."));
            }
            chief_tool(ctx, config, familiar, tool, &args).await
        }
        _ => return Err(format!("Grimoire has no tool named {tool}.")),
    };
    let _ = ctx.app.emit(CHANGED, ());
    result
}

async fn chief_tool(ctx: &crate::tools::Context, config: Config, chief: &str, tool: &str, args: &Value) -> Result<String, String> {
    let db = &ctx.db;
    match tool {
        "chief_roster" => {
            let run = match arg(args, "run") {
                "" => None,
                id => Some(live(db, chief, id)?.1),
            };
            let roster = roster(db, &config, run.as_ref(), &ctx.runtime.busy_agents())?;
            Ok(serde_json::to_string_pretty(&roster).unwrap_or_default())
        }
        "chief_start_goal" => {
            let (_, run) = open_run(db, arg(args, "goal"), "chat", None)?;
            Ok(format!("Opened goal run {}. Your autonomy: {} Start with chief_roster (run {}).", run.id, run.autonomy.scope(), run.id))
        }
        "chief_progress" => {
            let (_, run) = live(db, chief, arg(args, "run"))?;
            let note = arg(args, "note");
            if note.is_empty() {
                return Err("Write the progress note.".into());
            }
            log(db, &run.id, &short(note, 400))?;
            Ok("Noted.".into())
        }
        "chief_verify" => {
            let result = args.get("result").and_then(Value::as_str);
            let task = verify(db, chief, arg(args, "task"), arg(args, "verdict"), arg(args, "note"), result)?;
            Ok(format!("Recorded {} for {}'s task {}.", task.verdict.unwrap_or_default(), task.worker_name, task.id))
        }
        "chief_finish" => {
            let run = finish(db, chief, arg(args, "run"), arg(args, "reply"))?;
            let name = db.get_agent(chief)?.map_or_else(|| "The chief of staff".to_string(), |a| a.name);
            if db.get_agent(&run.origin)?.is_some() {
                let text = format!("{name} finished the goal you routed:\n\n{}", run.reply.as_deref().unwrap_or_default());
                ctx.runtime.deliver(&run.origin, run.home.clone(), text, &format!("{SOURCE}{name}"));
            }
            Ok("Finished. Now give the person the same consolidated reply in this chat.".into())
        }
        "chief_delegate" => delegate(ctx, chief, args).await,
        _ => Err(format!("Grimoire has no tool named {tool}.")),
    }
}

fn check_scope(db: &Db, from: &str, to: &str) -> Result<(), String> {
    let asker = db.get_agent(from)?.ok_or("The sender is gone.")?;
    let worker = db.get_agent(to)?.ok_or("The recipient is gone.")?;
    crate::delegation::allowed(crate::delegation::load(db).scope, &asker, &worker)
}

async fn delegate(ctx: &crate::tools::Context, chief: &str, args: &Value) -> Result<String, String> {
    let db = &ctx.db;
    let handoff = authorize(db, chief, arg(args, "run"), arg(args, "worker"), arg(args, "task"))?;
    let _ = ctx.app.emit(CHANGED, ());
    let (task, worker) = (&handoff.task, &handoff.worker);
    let chief_name = db.get_agent(chief)?.map_or_else(|| "The chief of staff".to_string(), |a| a.name);
    // The delegation setting's own prompt already asks for each handoff, so the person isn't asked twice.
    let policy = crate::delegation::load(db);
    if handoff.config.autonomy == Autonomy::Ask && !policy.approve {
        let request = approvals::Request {
            id: uuid::Uuid::new_v4().to_string(),
            agent_id: chief.to_string(),
            kind: "familiar",
            title: format!("{chief_name}, your chief of staff, wants to hand {} a task", worker.name),
            detail: worker_brief(&chief_name, &handoff.run.goal, &task.task),
            can_remember: false,
            secret: None,
        };
        if ctx.approvals.ask(&ctx.app, request).await == Decision::Deny {
            set_task(db, &task.id, "denied", Some("The person didn't allow this handoff."))?;
            log(db, &handoff.run.id, &format!("The person didn't let {} take a task.", worker.name))?;
            return Err(format!("The person didn't let you hand this to {}. Carry on without it.", worker.name));
        }
        // The person may have changed the settings while the question was open.
        if let Err(e) = live(db, chief, &handoff.run.id) {
            set_task(db, &task.id, "failed", Some(&e))?;
            return Err(e);
        }
        set_task(db, &task.id, "running", None)?;
        let _ = ctx.app.emit(CHANGED, ());
    }
    let message = worker_brief(&chief_name, &handoff.run.goal, &task.task);
    let outcome = crate::delegation::run_checked(ctx, chief, None, json!({ "familiar": worker.id, "message": message }), Some(&message), |target| {
        live(db, chief, &handoff.run.id)?;
        if target != worker.id || policy != crate::delegation::load(db) {
            return Err("The worker or delegation settings changed. Ask again.".into());
        }
        check_scope(db, chief, target)
    })
    .await;
    match outcome {
        Ok(text) => {
            set_task(db, &task.id, "done", Some(&text))?;
            log(db, &handoff.run.id, &format!("{} came back.", worker.name))?;
            Ok(format!("{text}\n\nTask {} is back. Check it, then call chief_verify with task {}.", task.id, task.id))
        }
        Err(e) if e.contains("didn't reply within") => {
            set_task(db, &task.id, "late", None)?;
            log(db, &handoff.run.id, &format!("{} is taking longer than 10 minutes.", worker.name))?;
            Err(format!("{e} When it comes, check it with chief_verify (task {}, with the reply as result).", task.id))
        }
        Err(e) => {
            let status = if e.contains("didn't let you") { "denied" } else { "failed" };
            set_task(db, &task.id, status, Some(&e))?;
            log(db, &handoff.run.id, &format!("{}'s task didn't go through: {}", worker.name, short(&e, 160)))?;
            Err(e)
        }
    }
}

/// `route_to_chief`: another familiar hands a goal to the chief. The reply comes back to it as a new message.
async fn route(ctx: &crate::tools::Context, caller: &str, goal: &str) -> Result<String, String> {
    let db = &ctx.db;
    let config = load(db)?.ok_or("Nobody is chief of staff right now. Do the work yourself, or ask a familiar directly.")?;
    if config.agent_id == caller {
        return Err("You're the chief of staff. Use chief_start_goal for a goal of your own.".into());
    }
    let asker = db.get_agent(caller)?.filter(|a| a.host.is_none()).ok_or("Only a familiar on this Mac can route a goal to the chief of staff.")?;
    if !ROUTED.under(caller, MAX_ROUTED, Instant::now()) {
        return Err(format!("You've routed {MAX_ROUTED} goals to the chief of staff in the last 10 minutes. Wait for its replies."));
    }
    let home = crate::chats::current(db, caller)?;
    let chief = db.get_agent(&config.agent_id)?.ok_or("The chief of staff no longer exists.")?;
    let policy = crate::delegation::load(db);
    crate::delegation::allowed(policy.scope, &asker, &chief)?;
    if policy.approve {
        let request = approvals::Request {
            id: uuid::Uuid::new_v4().to_string(),
            agent_id: caller.to_owned(),
            kind: "familiar",
            title: format!("{} wants to send a goal to {}", asker.name, chief.name),
            detail: goal.to_owned(),
            can_remember: false,
            secret: None,
        };
        if ctx.approvals.ask(&ctx.app, request).await == Decision::Deny {
            return Err("The person declined this goal.".into());
        }
    }
    let (current, run) = open_run(db, goal, caller, home.as_deref())?;
    if current.grant_id != config.grant_id || policy != crate::delegation::load(db) || check_scope(db, caller, &chief.id).is_err() {
        cancel(db, &run.id)?;
        return Err("The chief or delegation settings changed. Ask again.".into());
    }
    if let Err(e) = ctx.runtime.send(&chief.id, brief(&run, &asker.name), Some(&format!("{SOURCE}{}", asker.name))) {
        set_run(db, &run.id, "failed", None, Some(&e))?;
        return Err(format!("{} couldn't take the goal: {e}", chief.name));
    }
    Ok(format!(
        "Sent the goal to {}, the chief of staff (run {}). Its consolidated reply will come to you as a new message, so carry on now.",
        chief.name, run.id
    ))
}

// ---------- Commands ----------

#[tauri::command]
pub fn chief_overview(state: State<AppState>) -> Result<Overview, String> {
    overview(&state.db, 30)
}

#[tauri::command]
pub fn chief_save_settings(app: AppHandle, state: State<AppState>, settings: ConfigInput) -> Result<Overview, String> {
    save(&state.db, settings)?;
    let _ = app.emit(CHANGED, ());
    overview(&state.db, 30)
}

/// Starts a goal from the Chief of staff page: it goes to the chief's main chat.
#[tauri::command]
pub fn chief_start(app: AppHandle, state: State<AppState>, goal: String) -> Result<Overview, String> {
    let (config, run) = open_run(&state.db, &goal, "panel", None)?;
    if let Err(e) = state.runtime.send(&config.agent_id, brief(&run, "the person"), Some(&format!("{SOURCE}goal"))) {
        set_run(&state.db, &run.id, "failed", None, Some(&e))?;
        let _ = app.emit(CHANGED, ());
        return Err(e);
    }
    let _ = app.emit(CHANGED, ());
    overview(&state.db, 30)
}

#[tauri::command]
pub fn chief_cancel(app: AppHandle, state: State<AppState>, run_id: String) -> Result<Overview, String> {
    cancel(&state.db, &run_id)?;
    let _ = app.emit(CHANGED, ());
    overview(&state.db, 30)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Avatar, Provider};

    fn familiar(db: &Db, id: &str, name: &str) -> Agent {
        let agent = Agent {
            id: id.into(),
            name: name.into(),
            provider: Provider::Claude,
            model: None,
            workspace: format!("/tmp/{id}"),
            access: Access::Workspace,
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

    fn setup() -> Db {
        let db = Db::open_in_memory().unwrap();
        init(&db).unwrap();
        familiar(&db, "c", "Chief");
        familiar(&db, "w1", "Researcher");
        familiar(&db, "w2", "Writer");
        familiar(&db, "x", "Outsider");
        db
    }

    fn input(autonomy: Autonomy, workers: &[&str], max: u32) -> ConfigInput {
        ConfigInput { agent_id: Some("c".into()), autonomy, workers: workers.iter().map(|w| w.to_string()).collect(), max_handoffs: max }
    }

    #[test]
    fn init_is_idempotent_and_interrupts_leftover_handoffs() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1"], 3)).unwrap();
        let (_, run) = open_run(&db, "Plan the launch", "panel", None).unwrap();
        let task = authorize(&db, "c", &run.id, "w1", "Find dates").unwrap().task;
        init(&db).unwrap();
        init(&db).unwrap();
        assert_eq!(get_task(&db, &task.id).unwrap().unwrap().status, "interrupted");
        assert!(load(&db).unwrap().is_some(), "settings survive");
    }

    #[test]
    fn saving_checks_the_chief_and_workers() {
        let db = setup();
        familiar(&db, "r", "Remote");
        db.with(|c| c.execute("UPDATE agents SET host = 'me@studio' WHERE id = 'r'", [])).unwrap();
        let mut bad = input(Autonomy::Auto, &[], 3);
        bad.agent_id = Some("r".into());
        assert!(save(&db, bad).unwrap_err().contains("needs Grimoire's tools"));
        assert!(save(&db, input(Autonomy::Auto, &["c"], 3)).unwrap_err().contains("can't also be one of its workers"));
        assert!(save(&db, input(Autonomy::Auto, &["peer:m:a"], 3)).unwrap_err().contains("no longer exists"));
        assert!(save(&db, input(Autonomy::Auto, &[], 0)).unwrap_err().contains("between 1 and"));
        assert!(save(&db, input(Autonomy::Auto, &[], MAX_HANDOFFS + 1)).is_err());
        let saved = save(&db, input(Autonomy::Ask, &["w1", " w1 ", "w2"], 4)).unwrap().unwrap();
        assert_eq!(saved.workers, vec!["w1", "w2"]);
        assert_eq!(load(&db).unwrap().unwrap(), saved);
        // The same settings keep the grant; a change issues a new one.
        assert_eq!(save(&db, input(Autonomy::Ask, &["w1", "w2"], 4)).unwrap().unwrap().grant_id, saved.grant_id);
        assert_ne!(save(&db, input(Autonomy::Ask, &["w1"], 4)).unwrap().unwrap().grant_id, saved.grant_id);
        db.with(|c| c.execute("UPDATE agents SET provider = 'ollama' WHERE id = 'c'", [])).unwrap();
        assert!(open_run(&db, "Goal", "panel", None).unwrap_err().contains("no tools"), "it switched provider");
        let off = ConfigInput { agent_id: None, ..input(Autonomy::Auto, &[], 1) };
        assert_eq!(save(&db, off).unwrap(), None);
        assert_eq!(load(&db).unwrap(), None);
    }

    #[test]
    fn unreadable_settings_fail_closed() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1"], 3)).unwrap();
        db.with(|c| c.execute("UPDATE chief_config SET autonomy = 'everything'", [])).unwrap();
        assert!(load(&db).unwrap_err().contains("can't read"));
        assert!(open_run(&db, "Goal", "panel", None).is_err());
        let ask = json!({ "familiar": "w1", "message": "hi" });
        assert!(check_delegation(&db, "w2", "ask_familiar", &ask).is_err(), "nobody can be told apart from the chief");
        assert!(definitions(&db, "c").is_empty());
    }

    #[test]
    fn plan_only_chief_cannot_hand_off_by_any_route() {
        let db = setup();
        save(&db, input(Autonomy::Plan, &["w1"], 3)).unwrap();
        let (_, run) = open_run(&db, "Plan the launch", "panel", None).unwrap();
        assert!(authorize(&db, "c", &run.id, "w1", "Find dates").unwrap_err().contains("plan only"));
        let ask = json!({ "familiar": "Researcher", "message": "hi" });
        assert!(check_delegation(&db, "c", "ask_familiar", &ask).unwrap_err().contains("plan-only"));
        assert!(check_delegation(&db, "c~side-1", "message_familiar", &ask).is_err(), "a side conversation is still the chief");
        assert!(check_delegation(&db, "w1", "ask_familiar", &json!({ "familiar": "Chief", "message": "hi" })).is_ok());
        assert!(check_delegation(&db, "c", "list_familiars", &json!({})).is_ok());
        let names: Vec<String> = definitions(&db, "c").iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
        assert!(!names.contains(&"chief_delegate".to_string()));
        // A plan is a fine consolidated reply.
        assert_eq!(finish(&db, "c", &run.id, "Researcher finds dates, Writer drafts.").unwrap().status, "done");
    }

    #[test]
    fn ask_chief_uses_chief_delegate_and_auto_chief_stays_within_workers() {
        let db = setup();
        save(&db, input(Autonomy::Ask, &["w1"], 3)).unwrap();
        let ask = |to: &str| json!({ "familiar": to, "message": "hi" });
        assert!(check_delegation(&db, "c", "ask_familiar", &ask("w1")).unwrap_err().contains("chief_delegate"));
        let (_, run) = open_run(&db, "Goal", "panel", None).unwrap();
        assert_eq!(authorize(&db, "c", &run.id, "w1", "Do it").unwrap().task.status, "approval");

        save(&db, input(Autonomy::Auto, &["w1"], 3)).unwrap();
        assert!(check_delegation(&db, "c", "ask_familiar", &ask("Researcher")).is_err());
        assert!(check_delegation(&db, "c", "message_familiar", &ask("Outsider")).is_err());
        assert!(check_delegation(&db, "c", "ask_familiar", &ask("Nobody")).is_err());
    }

    #[test]
    fn handoffs_respect_workers_the_cap_and_the_caller() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1", "w2"], 2)).unwrap();
        let (_, run) = open_run(&db, "Goal", "panel", None).unwrap();
        assert!(authorize(&db, "x", &run.id, "w1", "Do it").unwrap_err().contains("Only the chief"));
        assert!(authorize(&db, "c", &run.id, "Outsider", "Do it").unwrap_err().contains("hasn't allowed"));
        assert!(authorize(&db, "c", &run.id, "Chief", "Do it").unwrap_err().contains("yourself"));
        assert!(authorize(&db, "c", &run.id, "w1", "  ").is_err());
        assert!(authorize(&db, "c", "nope", "w1", "Do it").unwrap_err().contains("no goal"));
        let first = authorize(&db, "c", &run.id, "Researcher", "Find dates").unwrap();
        assert_eq!(first.task.status, "running");
        assert_eq!(get_run(&db, &run.id).unwrap().unwrap().status, "working");
        authorize(&db, "c", &run.id, "w2", "Draft").unwrap();
        assert!(authorize(&db, "c", &run.id, "w1", "More").unwrap_err().contains("cap"));
    }

    #[test]
    fn changed_settings_make_running_goals_stale() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1", "w2"], 3)).unwrap();
        let (_, run) = open_run(&db, "Goal", "panel", None).unwrap();
        save(&db, input(Autonomy::Auto, &["w1"], 3)).unwrap();
        assert_eq!(get_run(&db, &run.id).unwrap().unwrap().status, "stale");
        assert!(authorize(&db, "c", &run.id, "w1", "Do it").unwrap_err().contains("already ended (stale)"));

        // A grant that changed without the save marking it, say from another window, still fails closed.
        let (_, run) = open_run(&db, "Goal 2", "panel", None).unwrap();
        db.with(|c| c.execute("UPDATE chief_config SET grant_id = 'other'", [])).unwrap();
        assert!(authorize(&db, "c", &run.id, "w1", "Do it").unwrap_err().contains("settings changed"));
        assert_eq!(get_run(&db, &run.id).unwrap().unwrap().status, "stale");

        // A deleted chief takes its settings with it, and its goals stop.
        let (_, run) = {
            save(&db, input(Autonomy::Auto, &["w1"], 4)).unwrap();
            open_run(&db, "Goal 3", "panel", None).unwrap()
        };
        db.delete_agent("c").unwrap();
        assert_eq!(load(&db).unwrap(), None);
        assert!(authorize(&db, "c", &run.id, "w1", "Do it").unwrap_err().contains("Nobody is chief"));
    }

    #[test]
    fn finishing_needs_every_result_checked() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1", "w2"], 4)).unwrap();
        let (_, run) = open_run(&db, "Goal", "panel", None).unwrap();
        let a = authorize(&db, "c", &run.id, "w1", "Find dates").unwrap().task;
        let b = authorize(&db, "c", &run.id, "w2", "Draft").unwrap().task;
        assert!(finish(&db, "c", &run.id, "Done").unwrap_err().contains("still working"));
        set_task(&db, &a.id, "done", Some("March 3")).unwrap();
        set_task(&db, &b.id, "late", None).unwrap();
        assert!(finish(&db, "c", &run.id, "Done").unwrap_err().contains("chief_verify"));
        assert!(verify(&db, "c", &a.id, "maybe", "Looked", None).is_err());
        assert!(verify(&db, "c", &a.id, "pass", " ", None).is_err());
        assert!(verify(&db, "x", &a.id, "pass", "Checked the calendar", None).is_err());
        assert_eq!(verify(&db, "c", &a.id, "pass", "Checked the calendar", None).unwrap().verdict.as_deref(), Some("pass"));
        assert!(verify(&db, "c", &b.id, "pass", "Read it", None).unwrap_err().contains("late"));
        let late = verify(&db, "c", &b.id, "pass", "Read it", Some("The draft")).unwrap();
        assert_eq!((late.status.as_str(), late.result.as_deref()), ("done", Some("The draft")));
        assert!(finish(&db, "c", &run.id, " ").is_err());
        let done = finish(&db, "c", &run.id, "Launch is March 3; draft attached.").unwrap();
        assert_eq!((done.status.as_str(), done.reply.as_deref()), ("done", Some("Launch is March 3; draft attached.")));
        assert!(verify(&db, "c", &a.id, "fail", "Again", None).unwrap_err().contains("already ended"));
        let view = overview(&db, 10).unwrap();
        assert_eq!(view.runs[0].tasks.len(), 2);
        assert!(view.runs[0].events.iter().any(|e| e.text.contains("Finished")));
    }

    #[test]
    fn cancelled_goals_refuse_the_chief() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1"], 4)).unwrap();
        let (_, run) = open_run(&db, "Goal", "panel", None).unwrap();
        cancel(&db, &run.id).unwrap();
        cancel(&db, &run.id).unwrap();
        assert_eq!(get_run(&db, &run.id).unwrap().unwrap().status, "cancelled");
        assert!(authorize(&db, "c", &run.id, "w1", "Do it").is_err());
        assert!(finish(&db, "c", &run.id, "Reply").is_err());
    }

    #[test]
    fn tools_show_by_role_and_main_chat_only() {
        let db = setup();
        assert!(definitions(&db, "c").is_empty(), "nobody is chief yet");
        save(&db, input(Autonomy::Ask, &["w1"], 3)).unwrap();
        let names = |caller: &str| definitions(&db, caller).iter().map(|d| d["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let chief = names("c");
        assert!(chief.contains(&"chief_delegate".to_string()) && !chief.contains(&"route_to_chief".to_string()));
        assert!(chief.iter().all(|n| TOOL_NAMES.contains(&n.as_str())));
        assert_eq!(names("w1"), vec!["route_to_chief"]);
        assert!(names("c~side").is_empty() && names("w1~side").is_empty());
        assert!(names("ghost").is_empty());
    }

    #[test]
    fn roster_shows_skills_workload_and_missing_workers() {
        let db = setup();
        save(&db, input(Autonomy::Auto, &["w1", "w2"], 4)).unwrap();
        db.with(|c| {
            c.execute("INSERT INTO skills (name, source, created_at, updated_at) VALUES ('research', 'local', 0, 0)", [])?;
            c.execute("INSERT INTO agent_skills (skill, agent_id) VALUES ('research', 'w1')", [])
        })
        .unwrap();
        let (config, run) = open_run(&db, "Goal", "panel", None).unwrap();
        authorize(&db, "c", &run.id, "w2", "Draft").unwrap();
        db.delete_agent("w2").unwrap();
        let roster = roster(&db, &config, Some(&run), &["w1".to_string()]).unwrap();
        assert_eq!(roster["autonomy"], "auto");
        assert_eq!(roster["run"]["handoffsLeft"], 3);
        let w1 = &roster["workers"][0];
        assert_eq!(w1["skills"], json!(["research"]));
        assert_eq!((w1["workload"]["busyInMainChat"].as_bool(), w1["available"].as_bool()), (Some(true), Some(false)));
        assert_eq!(roster["workers"][1]["missing"], true);
    }

    #[test]
    fn briefs_state_the_scope_and_run() {
        let db = setup();
        save(&db, input(Autonomy::Plan, &["w1"], 2)).unwrap();
        let (_, run) = open_run(&db, "Plan the launch", "panel", None).unwrap();
        let text = brief(&run, "the person");
        assert!(text.contains(&run.id) && text.contains("Plan only") && text.contains("can't hand work off"));
        assert!(open_run(&db, &"x".repeat(GOAL_MAX + 1), "panel", None).is_err());
        assert!(open_run(&db, "  ", "panel", None).is_err());
    }
}
