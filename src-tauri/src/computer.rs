//! Computer control: a familiar on this Mac can see the screen, read an app's controls, open apps,
//! click, type, press keys, and scroll, with the person's OK.
//!
//! It's off for every familiar until the person turns it on. Even then the familiar's first action
//! asks the person. Approval ends when the turn ends, the person stops it, the familiar releases
//! it, or 10 minutes pass without an action. One familiar controls the Mac at a time. The person can
//! watch from the Computer panel, take over (the familiar's actions wait), hand back, or stop.
//!
//! Every action checks again, right before it touches the Mac, that the switch is still on and the
//! session is still the familiar's. The familiar can't click or type into Grimoire's own windows, and
//! can't send input while any approval waits for an answer, so it can't approve its own requests.
//!
//! Input goes through CoreGraphics events, the screen through `/usr/sbin/screencapture`, and app
//! controls through System Events (`native`). macOS needs Accessibility and Screen Recording for
//! Grimoire; Grimoire only checks them and says where to allow them.

#[cfg(target_os = "macos")]
mod native;

use crate::approvals::{self, Approvals, Decision};
use crate::db::{now_ms, Agent, Db};
use rusqlite::params;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

pub const TOOL_NAMES: [&str; 8] =
    ["computer_screenshot", "computer_inspect", "computer_launch", "computer_click", "computer_type", "computer_key", "computer_scroll", "computer_release"];
pub const CHANGED: &str = "computer_changed";

/// A session nobody has used for this long ends, unless the person has taken over.
const IDLE: Duration = Duration::from_secs(10 * 60);
const TYPE_LIMIT: usize = 2_000;
const APP_NAME_LIMIT: usize = 100;
const SCROLL_LIMIT: i64 = 50;
const LOG_LIMIT: usize = 30;
/// UI elements one inspect lists.
const INSPECT_LIMIT: usize = 150;
const LABEL_LIMIT: usize = 80;
/// The panel's live view takes at most one screenshot this often.
const FRAME_EVERY: Duration = Duration::from_millis(900);
/// Lets the Mac draw the result of an action before the familiar hears what's in front.
const SETTLE: Duration = Duration::from_millis(400);

const ACCESSIBILITY: &str = "Grimoire doesn't have Accessibility access, which it needs to click, type, and read apps. Ask the person to allow Grimoire in System Settings, Privacy & Security, Accessibility, then try again.";
const SCREEN_RECORDING: &str = "Grimoire doesn't have Screen Recording access, which it needs to see the screen. Ask the person to allow Grimoire in System Settings, Privacy & Security, Screen Recording, then try again.";
const AUTOMATION: &str = "Grimoire isn't allowed to use System Events, which it needs to read apps. Ask the person to allow it in System Settings, Privacy & Security, Automation, under Grimoire, then try again.";
const NOT_ALLOWED: &str = "The person didn't allow computer control. Don't try again unless they ask you to.";
const STOPPED: &str = "The person stopped computer control. Don't try again unless they ask you to.";
const TAKEN_OVER: &str = "The person has taken over the Mac. Wait for them to hand it back, then try again.";
const APPROVAL_WAITING: &str = "An approval is waiting for the person's answer, so input is paused until they answer it.";
const GRIMOIRE_IN_FRONT: &str = "Grimoire is the app in front, and you can't type into it. Click or launch the app you want first.";

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- Storage ----

/// Creates the switch table. Safe to run at every launch.
pub fn init(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS computer_access (
               agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
               enabled_at INTEGER NOT NULL
             );",
        )
    })
}

pub fn enabled(db: &Db, agent_id: &str) -> Result<bool, String> {
    db.with(|c| c.prepare_cached("SELECT 1 FROM computer_access WHERE agent_id = ?1")?.exists(params![agent_id]))
}

fn enabled_ids(db: &Db) -> Result<Vec<String>, String> {
    db.with(|c| {
        let mut stmt = c.prepare_cached("SELECT agent_id FROM computer_access ORDER BY enabled_at")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    })
}

pub fn set_enabled(db: &Db, agent_id: &str, on: bool) -> Result<(), String> {
    if on {
        local_familiar(db, agent_id)?;
        db.with(|c| c.execute("INSERT OR IGNORE INTO computer_access (agent_id, enabled_at) VALUES (?1, ?2)", params![agent_id, now_ms()]))?;
    } else {
        db.with(|c| c.execute("DELETE FROM computer_access WHERE agent_id = ?1", params![agent_id]))?;
    }
    Ok(())
}

/// The familiar behind `caller`, if it may control this Mac at all: a familiar of this Mac, calling
/// from its own main chat. Side conversations, check-ins, and linked Macs never get control.
fn local_familiar(db: &Db, caller: &str) -> Result<Agent, String> {
    let (familiar, lane) = crate::side::split(caller);
    if lane.is_some() || familiar != caller {
        return Err("Computer control only works in a familiar's own chat.".into());
    }
    if crate::link::is_remote(caller) {
        return Err("Computer control only works for familiars on this Mac.".into());
    }
    let agent = db.get_agent(caller)?.ok_or("Only a familiar can control the computer.")?;
    if agent.host.is_some() || agent.provider.text_only() {
        return Err("Computer control needs a familiar with tools on this Mac.".into());
    }
    Ok(agent)
}

// ---- Tool definitions ----

/// The computer tools for `caller`, or none when it can't use them.
pub fn definitions(db: &Db, caller: &str) -> Vec<Value> {
    let allowed = local_familiar(db, caller).is_ok() && enabled(db, caller).unwrap_or(false);
    if allowed {
        tool_definitions()
    } else {
        vec![]
    }
}

fn tool_definitions() -> Vec<Value> {
    let point = |what: &str| {
        json!({
            "x": { "type": "number", "description": format!("Points from the left edge of the main display {what}.") },
            "y": { "type": "number", "description": format!("Points from the top edge of the main display {what}.") }
        })
    };
    let mut click = point("to click");
    click["button"] = json!({ "type": "string", "enum": ["left", "right"], "description": "Left by default." });
    click["double"] = json!({ "type": "boolean", "description": "Double-click." });
    let mut scroll = point("to scroll at");
    scroll["direction"] = json!({ "type": "string", "enum": ["up", "down", "left", "right"] });
    scroll["amount"] = json!({ "type": "integer", "minimum": 1, "maximum": SCROLL_LIMIT, "description": "Lines to scroll, 5 by default." });
    vec![
        json!({
            "name": "computer_screenshot",
            "description": "See the person's main display. Saves a JPEG and returns its path; open it with your file reading tool to look at it. One image pixel is one screen point, so pixel coordinates are click coordinates. Your first computer action asks the person for permission to control the Mac; only use these tools when the person asked you to do something on their Mac.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "computer_inspect",
            "description": "List the windows and controls of the app in front, or of a named running app: each control's role, label, and the center point to click. Faster and more exact than a screenshot for finding buttons and fields.",
            "inputSchema": {
                "type": "object",
                "properties": { "app": { "type": "string", "description": "A running app's name, like Safari. The app in front by default." } }
            }
        }),
        json!({
            "name": "computer_launch",
            "description": "Open an app by name, like Safari or Notes, or bring it to the front if it's running.",
            "inputSchema": { "type": "object", "properties": { "app": { "type": "string" } }, "required": ["app"] }
        }),
        json!({
            "name": "computer_click",
            "description": "Click at a point on the main display. Use a center from computer_inspect or a point from a screenshot. Clicks on Grimoire's own windows are refused.",
            "inputSchema": { "type": "object", "properties": click, "required": ["x", "y"] }
        }),
        json!({
            "name": "computer_type",
            "description": "Type text into the focused field of the app in front, as if from the keyboard. A new line presses Return. Click the field first. Never type passwords or codes; ask the person to enter those.",
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string", "maxLength": TYPE_LIMIT } },
                "required": ["text"]
            }
        }),
        json!({
            "name": "computer_key",
            "description": "Press a key or shortcut in the app in front, like return, escape, tab, down, pagedown, f5, cmd+c, or cmd+shift+t. Modifiers are cmd, shift, ctrl, and option.",
            "inputSchema": { "type": "object", "properties": { "keys": { "type": "string" } }, "required": ["keys"] }
        }),
        json!({
            "name": "computer_scroll",
            "description": "Scroll whatever is under a point on the main display.",
            "inputSchema": { "type": "object", "properties": scroll, "required": ["x", "y", "direction"] }
        }),
        json!({
            "name": "computer_release",
            "description": "Hand the Mac back to the person when you're done. Using a computer tool later asks them again.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
    ]
}

// ---- The Mac ----

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// One input event sequence for CoreGraphics. Points are global display points.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Click {
        x: f64,
        y: f64,
        button: Button,
        count: u8,
    },
    Scroll {
        x: f64,
        y: f64,
        lines_down: i32,
        lines_right: i32,
    },
    /// UTF-16 text, at most 20 units, so every app takes it in one event.
    Text(Vec<u16>),
    Key {
        code: u16,
        flags: u64,
    },
}

/// What computer control needs from the Mac. Tests use a stand-in.
pub trait Desktop: Send + Sync {
    fn permissions(&self) -> Permissions;
    /// The main display, in points, with its origin at (0, 0).
    fn screen(&self) -> Result<Rect, String>;
    /// Grimoire's visible windows, in global points.
    fn grimoire_windows(&self) -> Vec<Rect>;
    fn grimoire_in_front(&self) -> bool;
    fn approval_waiting(&self) -> bool;
    /// Saves a JPEG of the main display at `path`, `width` pixels wide.
    fn screenshot(&self, path: &Path, width: u32) -> Result<(), String>;
    /// The windows and controls of `app`, or of the app in front, as `native::INSPECT` returns them.
    fn inspect(&self, app: Option<&str>, limit: usize) -> Result<Value, String>;
    /// The app in front and its front window's title, when System Events says.
    fn front(&self) -> Option<String>;
    fn launch(&self, app: &str) -> Result<(), String>;
    fn post(&self, inputs: &[Input]) -> Result<(), String>;
}

struct System {
    app: AppHandle,
    approvals: Arc<Approvals>,
}

/// The real Mac, for the tools and the panel.
pub fn system(app: &AppHandle, approvals: Arc<Approvals>) -> Arc<dyn Desktop> {
    Arc::new(System { app: app.clone(), approvals })
}

impl Desktop for System {
    fn permissions(&self) -> Permissions {
        #[cfg(target_os = "macos")]
        return native::permissions();
        #[cfg(not(target_os = "macos"))]
        Permissions { accessibility: false, screen_recording: false }
    }
    fn screen(&self) -> Result<Rect, String> {
        #[cfg(target_os = "macos")]
        return Ok(native::main_display());
        #[cfg(not(target_os = "macos"))]
        Err(MAC_ONLY.into())
    }
    fn grimoire_windows(&self) -> Vec<Rect> {
        self.app
            .webview_windows()
            .values()
            .filter(|w| w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false))
            .filter_map(|w| {
                let scale = w.scale_factor().ok()?;
                let at = w.outer_position().ok()?.to_logical::<f64>(scale);
                let size = w.outer_size().ok()?.to_logical::<f64>(scale);
                Some(Rect { x: at.x, y: at.y, width: size.width, height: size.height })
            })
            .collect()
    }
    fn grimoire_in_front(&self) -> bool {
        #[cfg(target_os = "macos")]
        return objc2_app_kit::NSRunningApplication::currentApplication().isActive();
        #[cfg(not(target_os = "macos"))]
        true
    }
    fn approval_waiting(&self) -> bool {
        !self.approvals.waiting().is_empty()
    }
    fn screenshot(&self, path: &Path, width: u32) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return native::screenshot(path, width);
        #[cfg(not(target_os = "macos"))]
        Err(MAC_ONLY.into())
    }
    fn inspect(&self, app: Option<&str>, limit: usize) -> Result<Value, String> {
        #[cfg(target_os = "macos")]
        return native::inspect(app, limit);
        #[cfg(not(target_os = "macos"))]
        Err(MAC_ONLY.into())
    }
    fn front(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        return native::front();
        #[cfg(not(target_os = "macos"))]
        None
    }
    fn launch(&self, app: &str) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return native::launch(app);
        #[cfg(not(target_os = "macos"))]
        Err(MAC_ONLY.into())
    }
    fn post(&self, inputs: &[Input]) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return native::post(inputs);
        #[cfg(not(target_os = "macos"))]
        Err(MAC_ONLY.into())
    }
}

#[cfg(not(target_os = "macos"))]
const MAC_ONLY: &str = "Computer control only works on a Mac.";

// ---- Checking what the familiar asks for ----

fn number(args: &Value, key: &str) -> Result<f64, String> {
    args.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).ok_or(format!("Give {key} as a number of points."))
}

/// A point the familiar may send input to: on the main display and outside Grimoire's windows.
fn check_point(desktop: &dyn Desktop, args: &Value) -> Result<(f64, f64), String> {
    let (x, y) = (number(args, "x")?.round(), number(args, "y")?.round());
    let screen = desktop.screen()?;
    if !screen.contains(x, y) {
        return Err(format!("({x}, {y}) is off the main display, which is {} by {} points.", screen.width, screen.height));
    }
    if desktop.grimoire_windows().iter().any(|w| w.contains(x, y)) {
        return Err("That point is on Grimoire's own window, which you can't control. Move to another app first.".into());
    }
    Ok((x, y))
}

/// An app name `open -a` takes: no paths, no options, and never Grimoire itself.
fn check_app_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let name = name.strip_suffix(".app").unwrap_or(name).trim();
    if name.is_empty() {
        return Err("Name the app to open, like Safari.".into());
    }
    if name.chars().count() > APP_NAME_LIMIT || name.contains('/') || name.starts_with(['-', '.']) || name.chars().any(char::is_control) {
        return Err(format!("\"{name}\" isn't an app name. Give the name only, like Notes."));
    }
    if name.eq_ignore_ascii_case("grimoire") {
        return Err("You can't control Grimoire itself.".into());
    }
    Ok(name.to_string())
}

const COMMAND: u64 = 0x10_0000;
const SHIFT: u64 = 0x2_0000;
const CONTROL: u64 = 0x4_0000;
const OPTION: u64 = 0x8_0000;
const RETURN: u16 = 0x24;
const TAB: u16 = 0x30;

/// Virtual key codes for named keys and US keyboard characters.
fn key_code(name: &str) -> Option<u16> {
    let named = match name {
        "return" | "enter" => RETURN,
        "tab" => TAB,
        "space" => 0x31,
        "delete" | "backspace" => 0x33,
        "forwarddelete" => 0x75,
        "escape" | "esc" => 0x35,
        "left" => 0x7B,
        "right" => 0x7C,
        "down" => 0x7D,
        "up" => 0x7E,
        "home" => 0x73,
        "end" => 0x77,
        "pageup" => 0x74,
        "pagedown" => 0x79,
        "f1" => 0x7A,
        "f2" => 0x78,
        "f3" => 0x63,
        "f4" => 0x76,
        "f5" => 0x60,
        "f6" => 0x61,
        "f7" => 0x62,
        "f8" => 0x64,
        "f9" => 0x65,
        "f10" => 0x6D,
        "f11" => 0x67,
        "f12" => 0x6F,
        _ => {
            let mut chars = name.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            const KEYS: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`";
            return KEYS.char_indices().find(|&(_, k)| k == c && k != '\0').map(|(i, _)| i as u16);
        }
    };
    Some(named)
}

/// Reads "cmd+shift+t" into a key code and modifier flags.
fn parse_keys(keys: &str) -> Result<(u16, u64), String> {
    let keys = keys.trim().to_lowercase();
    let unknown = || format!("\"{keys}\" isn't a key Grimoire knows. Try return, escape, tab, up, pagedown, f5, cmd+c, or cmd+shift+t.");
    // "cmd++" presses plus's key; a lone "+" too.
    let (mods, key) = match keys.strip_suffix("++") {
        Some(mods) => (mods, "="),
        None if keys == "+" => ("", "="),
        None => keys.rsplit_once('+').unwrap_or(("", &keys)),
    };
    let mut flags = if keys.ends_with('+') && key == "=" { SHIFT } else { 0 };
    for m in mods.split('+').filter(|m| !m.is_empty()) {
        flags |= match m.trim() {
            "cmd" | "command" | "meta" => COMMAND,
            "shift" => SHIFT,
            "ctrl" | "control" => CONTROL,
            "option" | "opt" | "alt" => OPTION,
            _ => return Err(unknown()),
        };
    }
    Ok((key_code(key.trim()).ok_or_else(unknown)?, flags))
}

/// Typing as input events: text in chunks of at most 20 UTF-16 units, kept whole around surrogate
/// pairs, with Return for each new line and Tab for each tab.
fn type_inputs(text: &str) -> Result<Vec<Input>, String> {
    if text.is_empty() {
        return Err("Give the text to type.".into());
    }
    if text.chars().count() > TYPE_LIMIT {
        return Err(format!("Type at most {TYPE_LIMIT} characters at a time."));
    }
    let mut inputs = Vec::new();
    let mut chunk: Vec<u16> = Vec::new();
    for c in text.replace("\r\n", "\n").chars() {
        let key = match c {
            '\n' | '\r' => Some(RETURN),
            '\t' => Some(TAB),
            c if c.is_control() => return Err("The text has a control character in it. Use computer_key for special keys.".into()),
            _ => None,
        };
        if let Some(code) = key {
            if !chunk.is_empty() {
                inputs.push(Input::Text(std::mem::take(&mut chunk)));
            }
            inputs.push(Input::Key { code, flags: 0 });
            continue;
        }
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if chunk.len() + units.len() > 20 {
            inputs.push(Input::Text(std::mem::take(&mut chunk)));
        }
        chunk.extend_from_slice(units);
    }
    if !chunk.is_empty() {
        inputs.push(Input::Text(chunk));
    }
    Ok(inputs)
}

fn scroll_input(desktop: &dyn Desktop, args: &Value) -> Result<(Input, String), String> {
    let (x, y) = check_point(desktop, args)?;
    let amount = match args.get("amount") {
        None | Some(Value::Null) => 5,
        Some(n) => n.as_i64().filter(|n| (1..=SCROLL_LIMIT).contains(n)).ok_or(format!("Scroll between 1 and {SCROLL_LIMIT} lines."))?,
    } as i32;
    let direction = args.get("direction").and_then(Value::as_str).unwrap_or_default();
    let (lines_down, lines_right) = match direction {
        "down" => (amount, 0),
        "up" => (-amount, 0),
        "right" => (0, amount),
        "left" => (0, -amount),
        _ => return Err("Give the direction: up, down, left, or right.".into()),
    };
    Ok((Input::Scroll { x, y, lines_down, lines_right }, format!("Scrolled {direction} {amount} lines at ({x}, {y}).")))
}

/// "AXPopUpButton" as "pop up button".
fn role_name(role: &str) -> String {
    let role = role.strip_prefix("AX").unwrap_or(role);
    let mut out = String::new();
    for (i, c) in role.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn clip(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    format!("{}…", text.chars().take(limit).collect::<String>())
}

/// What `computer_inspect` tells the familiar.
fn format_inspect(found: &Value) -> String {
    if let Some(missing) = found.get("missing").and_then(Value::as_str) {
        return format!("No running app is called \"{missing}\". Launch it first, or check its name.");
    }
    let Some(app) = found.get("app").and_then(Value::as_str) else {
        return "No app is in front.".into();
    };
    let int = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0).round();
    let mut out = format!("App: {app}\n");
    let windows = found.get("windows").and_then(Value::as_array).cloned().unwrap_or_default();
    if windows.is_empty() {
        out.push_str("It has no open windows.\n");
    }
    for w in &windows {
        let name = clip(w.get("name").and_then(Value::as_str).unwrap_or_default(), LABEL_LIMIT);
        out.push_str(&format!("Window \"{name}\" at ({}, {}), {} by {}\n", int(w, "x"), int(w, "y"), int(w, "w"), int(w, "h")));
    }
    let elements = found.get("elements").and_then(Value::as_array).cloned().unwrap_or_default();
    if !elements.is_empty() {
        out.push('\n');
    }
    for (i, e) in elements.iter().take(INSPECT_LIMIT).enumerate() {
        let role = role_name(e.get("role").and_then(Value::as_str).unwrap_or("element"));
        let label = clip(e.get("label").and_then(Value::as_str).unwrap_or_default(), LABEL_LIMIT);
        let (x, y) = ((int(e, "x") + int(e, "w") / 2.0).round(), (int(e, "y") + int(e, "h") / 2.0).round());
        let label = if label.is_empty() { String::new() } else { format!(" \"{label}\"") };
        out.push_str(&format!("[{}] {role}{label} at ({x}, {y})\n", i + 1));
    }
    if found.get("more").and_then(Value::as_bool).unwrap_or(false) || elements.len() > INSPECT_LIMIT {
        out.push_str("[The app has more controls than this. Take a screenshot to see the rest.]\n");
    } else if elements.is_empty() && !windows.is_empty() {
        out.push_str("\nSystem Events listed no controls. Take a screenshot instead.\n");
    }
    out.trim_end().to_string()
}

// ---- Sessions ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub at: i64,
    pub text: String,
    pub ok: bool,
}

#[derive(Debug, Clone)]
struct Session {
    id: u64,
    agent_id: String,
    name: String,
    /// False while the person hasn't answered the request yet.
    active: bool,
    /// The person has taken over; the familiar's actions wait.
    person: bool,
    started_at: i64,
    last_used: Instant,
    log: VecDeque<Entry>,
}

/// The session as the panel shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub agent_id: String,
    pub name: String,
    pub asking: bool,
    pub person: bool,
    pub started_at: i64,
    pub log: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub permissions: Permissions,
    /// Familiars with computer control on.
    pub enabled: Vec<String>,
    pub session: Option<SessionView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub agent_id: String,
    pub data: String,
    pub width: f64,
    pub height: f64,
    pub at: i64,
}

#[derive(Default)]
pub struct Computer {
    current: Mutex<Option<Session>>,
    /// One action on the Mac at a time, and the person's take over waits for the action under way.
    act: tokio::sync::Mutex<()>,
    next: AtomicU64,
    frame: Mutex<Option<(Instant, Frame)>>,
}

fn computer() -> &'static Computer {
    static COMPUTER: OnceLock<Computer> = OnceLock::new();
    COMPUTER.get_or_init(Computer::default)
}

/// Where a familiar's screenshots go. Callers pass an id they looked up in the database.
fn familiar_dir(root: &Path, agent_id: &str) -> PathBuf {
    let name: String = agent_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    root.join(name)
}

fn screenshot_path(root: &Path, agent_id: &str) -> PathBuf {
    familiar_dir(root, agent_id).join("screen.jpg")
}

impl Computer {
    fn view(&self) -> Option<SessionView> {
        guard(&self.current).as_ref().map(|s| SessionView {
            agent_id: s.agent_id.clone(),
            name: s.name.clone(),
            asking: !s.active,
            person: s.person,
            started_at: s.started_at,
            log: s.log.iter().cloned().collect(),
        })
    }

    /// Ends an idle session. True when one ended.
    fn expire(&self, root: &Path) -> bool {
        let idle = guard(&self.current).as_ref().is_some_and(|s| s.active && s.last_used.elapsed() > IDLE);
        idle && self.end(root, None)
    }

    /// Ends the session, or only `agent_id`'s. Its screenshots go with it. True when one ended.
    fn end(&self, root: &Path, agent_id: Option<&str>) -> bool {
        let ended = {
            let mut current = guard(&self.current);
            match current.as_ref() {
                Some(s) if agent_id.is_none_or(|id| id == s.agent_id) => current.take(),
                _ => None,
            }
        };
        let Some(session) = ended else { return false };
        *guard(&self.frame) = None;
        let _ = std::fs::remove_file(screenshot_path(root, &session.agent_id));
        true
    }

    fn record(&self, id: u64, text: String, ok: bool) {
        if let Some(s) = guard(&self.current).as_mut().filter(|s| s.id == id) {
            s.last_used = Instant::now();
            if s.log.len() == LOG_LIMIT {
                s.log.pop_front();
            }
            s.log.push_back(Entry { at: now_ms(), text, ok });
        }
    }

    /// The familiar's active session, asking the person to start one when there's none.
    async fn session<Ask, Answer>(&self, root: &Path, agent: &Agent, ask: Ask, notify: &(dyn Fn() + Sync)) -> Result<u64, String>
    where
        Ask: FnOnce(approvals::Request) -> Answer,
        Answer: std::future::Future<Output = Decision>,
    {
        if self.expire(root) {
            notify();
        }
        let id = {
            let mut current = guard(&self.current);
            match current.as_ref() {
                Some(s) if s.agent_id == agent.id && s.active => return Ok(s.id),
                Some(s) if s.agent_id == agent.id => return Err("The person hasn't answered your request to control the Mac yet. Wait for it.".into()),
                Some(s) => return Err(format!("{} is controlling the Mac right now. Try again when it's done.", s.name)),
                None => {
                    let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
                    *current = Some(Session {
                        id,
                        agent_id: agent.id.clone(),
                        name: agent.name.clone(),
                        active: false,
                        person: false,
                        started_at: now_ms(),
                        last_used: Instant::now(),
                        log: VecDeque::new(),
                    });
                    id
                }
            }
        };
        notify();
        let request = approvals::Request {
            id: uuid::Uuid::new_v4().to_string(),
            agent_id: agent.id.clone(),
            kind: "computer",
            title: format!("{} wants to control your Mac", agent.name),
            detail: "It can see your screen, open apps, click, type, and press keys for this turn only. Stop it at any time. Control ends after 10 idle minutes. Watch, take over, or stop it from the Computer panel.".into(),
            can_remember: false,
            secret: None,
        };
        let decision = ask(request).await;
        let mut current = guard(&self.current);
        let ours = current.as_mut().filter(|s| s.id == id);
        let result = match (ours, decision) {
            (None, _) => Err(STOPPED.to_string()),
            (Some(_), Decision::Deny) => {
                *current = None;
                Err(NOT_ALLOWED.to_string())
            }
            (Some(s), _) => {
                s.active = true;
                s.started_at = now_ms();
                s.last_used = Instant::now();
                Ok(id)
            }
        };
        drop(current);
        notify();
        result
    }

    /// Checks, under the action lock, that session `id` may act right now.
    fn still_ours(&self, db: &Db, root: &Path, id: u64, agent_id: &str) -> Result<(), String> {
        let state = guard(&self.current).as_ref().filter(|s| s.id == id).map(|s| s.person);
        match state {
            None => Err(STOPPED.into()),
            Some(true) => Err(TAKEN_OVER.into()),
            Some(false) if !enabled(db, agent_id).unwrap_or(false) => {
                self.end(root, Some(agent_id));
                Err("The person turned computer control off for you.".into())
            }
            Some(false) => Ok(()),
        }
    }

    fn set_frame(&self, agent_id: &str, path: &Path, screen: Rect) -> Result<(), String> {
        use base64::Engine;
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the screenshot: {e}"))?;
        let frame = Frame {
            agent_id: agent_id.into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            width: screen.width,
            height: screen.height,
            at: now_ms(),
        };
        *guard(&self.frame) = Some((Instant::now(), frame));
        Ok(())
    }
}

// ---- Running a tool ----

pub struct Env<'a> {
    pub db: &'a Db,
    pub desktop: Arc<dyn Desktop>,
    /// Where screenshots go, one folder per familiar.
    pub root: &'a Path,
    /// Tells the panel something changed.
    pub notify: &'a (dyn Fn() + Sync),
}

/// Runs one computer tool for `caller`, which the parent routes only from local main chats.
pub async fn call(ctx: &crate::tools::Context, caller: &str, tool: &str, args: Value) -> Result<String, String> {
    if !ctx.runtime.is_busy(caller) {
        return Err("Computer control needs an active chat turn.".into());
    }
    let root = root(&ctx.app)?;
    let app = ctx.app.clone();
    let notify = move || {
        let _ = app.emit(CHANGED, ());
    };
    let env = Env { db: &ctx.db, desktop: system(&ctx.app, ctx.approvals.clone()), root: &root, notify: &notify };
    run(&env, computer(), caller, tool, args, |question| ctx.approvals.ask(&ctx.app, question)).await
}

fn root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("computer"))
}

async fn blocking<T: Send + 'static>(desktop: &Arc<dyn Desktop>, f: impl FnOnce(&dyn Desktop) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let desktop = desktop.clone();
    tokio::task::spawn_blocking(move || f(desktop.as_ref())).await.map_err(|e| e.to_string())?
}

pub async fn run<Ask, Answer>(env: &Env<'_>, computer: &Computer, caller: &str, tool: &str, args: Value, ask: Ask) -> Result<String, String>
where
    Ask: FnOnce(approvals::Request) -> Answer,
    Answer: std::future::Future<Output = Decision>,
{
    if !TOOL_NAMES.contains(&tool) {
        return Err(format!("Grimoire has no tool named {tool}."));
    }
    let agent = local_familiar(env.db, caller)?;
    if !enabled(env.db, caller)? {
        return Err(format!("Computer control is off for {}. The person can turn it on in the Computer panel.", agent.name));
    }
    if tool == "computer_release" {
        let _action = computer.act.lock().await;
        if computer.end(env.root, Some(caller)) {
            (env.notify)();
        }
        return Ok("You handed the Mac back.".into());
    }
    let id = computer.session(env.root, &agent, ask, env.notify).await?;
    let action = computer.act.lock().await;
    computer.still_ours(env.db, env.root, id, caller)?;
    // Inspect can take seconds. Stop and Take over shouldn't wait for System Events.
    let result = act(env, computer, &agent, tool, &args, action).await;
    computer.still_ours(env.db, env.root, id, caller)?;
    let line = match &result {
        Ok(text) => text.lines().next().unwrap_or_default().to_string(),
        Err(e) => format!("{tool} failed: {e}"),
    };
    computer.record(id, clip(&line, 200), result.is_ok());
    (env.notify)();
    result
}

/// What's in front after an action, for the familiar.
async fn after(desktop: &Arc<dyn Desktop>) -> String {
    tokio::time::sleep(SETTLE).await;
    match blocking(desktop, |d| Ok(d.front())).await.ok().flatten() {
        Some(front) => format!("\nIn front: {front}"),
        None => String::new(),
    }
}

async fn act(env: &Env<'_>, computer: &Computer, agent: &Agent, tool: &str, args: &Value, action: tokio::sync::MutexGuard<'_, ()>) -> Result<String, String> {
    let desktop = &env.desktop;
    let permissions = desktop.permissions();
    let needs_input = matches!(tool, "computer_click" | "computer_type" | "computer_key" | "computer_scroll");
    if (needs_input || tool == "computer_inspect") && !permissions.accessibility {
        return Err(ACCESSIBILITY.into());
    }
    if needs_input && desktop.approval_waiting() {
        return Err(APPROVAL_WAITING.into());
    }
    match tool {
        "computer_screenshot" => {
            if !permissions.screen_recording {
                return Err(SCREEN_RECORDING.into());
            }
            let screen = desktop.screen()?;
            let path = screenshot_path(env.root, &agent.id);
            make_private_dir(path.parent().unwrap_or(env.root))?;
            let saved = path.clone();
            blocking(desktop, move |d| d.screenshot(&saved, screen.width.round() as u32)).await?;
            computer.set_frame(&agent.id, &path, screen)?;
            drop(action);
            Ok(format!(
                "Saved a screenshot of the main display at {}. It's {} by {} pixels, one per screen point, so its pixel coordinates are click coordinates. Open it with your file reading tool to see it.{}",
                path.display(),
                screen.width,
                screen.height,
                after(desktop).await
            ))
        }
        "computer_inspect" => {
            let app = args.get("app").and_then(Value::as_str).map(str::trim).filter(|a| !a.is_empty()).map(String::from);
            if let Some(name) = &app {
                if name.eq_ignore_ascii_case("grimoire") {
                    return Err("You can't control Grimoire itself.".into());
                }
            }
            drop(action);
            let found = blocking(desktop, move |d| d.inspect(app.as_deref(), INSPECT_LIMIT)).await?;
            Ok(format_inspect(&found))
        }
        "computer_launch" => {
            let name = check_app_name(args.get("app").and_then(Value::as_str).unwrap_or_default())?;
            let opened = name.clone();
            blocking(desktop, move |d| d.launch(&opened)).await?;
            drop(action);
            tokio::time::sleep(Duration::from_millis(600)).await;
            Ok(format!("Opened {name}.{}", after(desktop).await))
        }
        "computer_click" => {
            let (x, y) = check_point(desktop.as_ref(), args)?;
            let button = match args.get("button").and_then(Value::as_str) {
                None | Some("left") => Button::Left,
                Some("right") => Button::Right,
                Some(_) => return Err("The button is left or right.".into()),
            };
            let double = args.get("double").and_then(Value::as_bool).unwrap_or(false);
            let input = Input::Click { x, y, button, count: if double { 2 } else { 1 } };
            blocking(desktop, move |d| d.post(&[input])).await?;
            drop(action);
            let what = match (double, button) {
                (true, Button::Right) => "Double right-clicked",
                (true, Button::Left) => "Double-clicked",
                (false, Button::Right) => "Right-clicked",
                (false, Button::Left) => "Clicked",
            };
            Ok(format!("{what} at ({x}, {y}).{}", after(desktop).await))
        }
        "computer_type" => {
            let text = args.get("text").and_then(Value::as_str).unwrap_or_default();
            let inputs = type_inputs(text)?;
            if desktop.grimoire_in_front() {
                return Err(GRIMOIRE_IN_FRONT.into());
            }
            let count = text.chars().count();
            blocking(desktop, move |d| d.post(&inputs)).await?;
            drop(action);
            Ok(format!("Typed {count} characters.{}", after(desktop).await))
        }
        "computer_key" => {
            let keys = args.get("keys").and_then(Value::as_str).unwrap_or_default();
            let (code, flags) = parse_keys(keys)?;
            if desktop.grimoire_in_front() {
                return Err(GRIMOIRE_IN_FRONT.into());
            }
            blocking(desktop, move |d| d.post(&[Input::Key { code, flags }])).await?;
            drop(action);
            Ok(format!("Pressed {}.{}", keys.trim(), after(desktop).await))
        }
        "computer_scroll" => {
            let (input, text) = scroll_input(desktop.as_ref(), args)?;
            blocking(desktop, move |d| d.post(&[input])).await?;
            drop(action);
            Ok(format!("{text}{}", after(desktop).await))
        }
        _ => Err(format!("Grimoire has no tool named {tool}.")),
    }
}

fn make_private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("Couldn't make the screenshot folder: {e}"))
}

// ---- The panel ----

fn overview(db: &Db, desktop: &dyn Desktop, root: &Path, notify: impl Fn()) -> Result<Overview, String> {
    let computer = computer();
    if computer.expire(root) {
        notify();
    }
    Ok(Overview { permissions: desktop.permissions(), enabled: enabled_ids(db)?, session: computer.view() })
}

// A queued ritual or a delivered message must never inherit this turn's approval.
pub(crate) fn turn_ended(app: &AppHandle, agent_id: &str) {
    if let Ok(root) = root(app) {
        if computer().end(&root, Some(agent_id)) {
            changed(app);
        }
    }
}

fn changed(app: &AppHandle) {
    let _ = app.emit(CHANGED, ());
}

#[tauri::command]
pub fn computer_status(app: AppHandle, state: State<crate::AppState>) -> Result<Overview, String> {
    overview(&state.db, system(&app, state.approvals.clone()).as_ref(), &root(&app)?, || changed(&app))
}

/// Turns computer control on or off for one familiar. Off ends its session at once.
#[tauri::command]
pub async fn computer_set_enabled(app: AppHandle, state: State<'_, crate::AppState>, agent_id: String, enabled: bool) -> Result<Overview, String> {
    crate::link::local_only(&agent_id)?;
    set_enabled(&state.db, &agent_id, enabled)?;
    let root = root(&app)?;
    if !enabled {
        // After any action under way, so nothing reaches the Mac once the switch reads off.
        let _act = computer().act.lock().await;
        computer().end(&root, Some(&agent_id));
    }
    changed(&app);
    overview(&state.db, system(&app, state.approvals.clone()).as_ref(), &root, || {})
}

/// Ends the session, or turns down a request still waiting.
#[tauri::command]
pub async fn computer_stop(app: AppHandle, state: State<'_, crate::AppState>) -> Result<Overview, String> {
    let root = root(&app)?;
    {
        let _act = computer().act.lock().await;
        computer().end(&root, None);
    }
    changed(&app);
    overview(&state.db, system(&app, state.approvals.clone()).as_ref(), &root, || {})
}

/// The person takes over (`person` true): the familiar's actions wait. False hands it back.
#[tauri::command]
pub async fn computer_control(app: AppHandle, state: State<'_, crate::AppState>, person: bool) -> Result<Overview, String> {
    {
        let _act = computer().act.lock().await;
        let mut current = guard(&computer().current);
        let session = current.as_mut().filter(|s| s.active).ok_or("No familiar is controlling the Mac.")?;
        session.person = person;
        session.last_used = Instant::now();
    }
    changed(&app);
    overview(&state.db, system(&app, state.approvals.clone()).as_ref(), &root(&app)?, || {})
}

/// What the familiar sees, refreshed for the panel's live view while a session is on.
#[tauri::command]
pub async fn computer_frame(app: AppHandle, state: State<'_, crate::AppState>) -> Result<Option<Frame>, String> {
    let computer = computer();
    let root = root(&app)?;
    let _act = computer.act.lock().await;
    if computer.expire(&root) {
        changed(&app);
    }
    let Some((agent_id, id)) = guard(&computer.current).as_ref().filter(|s| s.active && !s.person).map(|s| (s.agent_id.clone(), s.id)) else {
        return Ok(None);
    };
    computer.still_ours(&state.db, &root, id, &agent_id)?;
    let fresh = guard(&computer.frame).as_ref().filter(|(at, f)| at.elapsed() < FRAME_EVERY && f.agent_id == agent_id).map(|(_, f)| f.clone());
    if fresh.is_some() {
        return Ok(fresh);
    }
    let desktop = system(&app, state.approvals.clone());
    if !desktop.permissions().screen_recording {
        return Err("Allow Grimoire in System Settings, Privacy & Security, Screen Recording to watch.".into());
    }
    let screen = desktop.screen()?;
    make_private_dir(&root)?;
    let path = root.join("live.jpg");
    let saved = path.clone();
    let capture =
        blocking(&desktop, move |d| d.screenshot(&saved, screen.width.round() as u32)).await.and_then(|()| computer.set_frame(&agent_id, &path, screen));
    let _ = std::fs::remove_file(&path);
    capture?;
    // A stop while the screenshot was taken drops it.
    if guard(&computer.current).as_ref().is_none_or(|s| s.id != id || s.person) {
        *guard(&computer.frame) = None;
        return Ok(None);
    }
    Ok(guard(&computer.frame).as_ref().map(|(_, f)| f.clone()))
}

/// Opens System Settings at the pane where the person allows Grimoire. Grimoire never changes it.
#[tauri::command]
pub fn computer_open_settings(pane: String) -> Result<(), String> {
    let anchor = match pane.as_str() {
        "accessibility" => "Privacy_Accessibility",
        "screenRecording" => "Privacy_ScreenCapture",
        "automation" => "Privacy_Automation",
        _ => return Err("No such settings pane.".into()),
    };
    std::process::Command::new("/usr/bin/open")
        .arg(format!("x-apple.systempreferences:com.apple.preference.security?{anchor}"))
        .status()
        .map_err(|e| format!("Couldn't open System Settings: {e}"))
        .and_then(|s| if s.success() { Ok(()) } else { Err("System Settings didn't open.".into()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Avatar, Provider};
    use std::sync::atomic::AtomicBool;

    fn agent(id: &str, name: &str, host: Option<&str>) -> Agent {
        Agent {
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
            host: host.map(String::from),
            created_at: now_ms(),
        }
    }

    fn setup() -> Db {
        let db = Db::open_in_memory().unwrap();
        init(&db).unwrap();
        init(&db).unwrap();
        db.insert_agent(&agent("r1", "Researcher", None)).unwrap();
        db.insert_agent(&agent("w1", "Writer", None)).unwrap();
        db
    }

    #[derive(Default)]
    struct Fake {
        posted: Mutex<Vec<Input>>,
        launched: Mutex<Vec<String>>,
        no_accessibility: bool,
        grimoire_front: AtomicBool,
        approval: AtomicBool,
    }

    impl Desktop for Fake {
        fn permissions(&self) -> Permissions {
            Permissions { accessibility: !self.no_accessibility, screen_recording: true }
        }
        fn screen(&self) -> Result<Rect, String> {
            Ok(Rect { x: 0.0, y: 0.0, width: 1440.0, height: 900.0 })
        }
        fn grimoire_windows(&self) -> Vec<Rect> {
            vec![Rect { x: 1000.0, y: 100.0, width: 400.0, height: 600.0 }]
        }
        fn grimoire_in_front(&self) -> bool {
            self.grimoire_front.load(Ordering::Relaxed)
        }
        fn approval_waiting(&self) -> bool {
            self.approval.load(Ordering::Relaxed)
        }
        fn screenshot(&self, path: &Path, width: u32) -> Result<(), String> {
            std::fs::write(path, format!("jpeg {width}")).map_err(|e| e.to_string())
        }
        fn inspect(&self, app: Option<&str>, _: usize) -> Result<Value, String> {
            Ok(json!({ "app": app.unwrap_or("Notes"), "windows": [], "elements": [] }))
        }
        fn front(&self) -> Option<String> {
            Some("Notes, \"Shopping\"".into())
        }
        fn launch(&self, app: &str) -> Result<(), String> {
            guard(&self.launched).push(app.into());
            Ok(())
        }
        fn post(&self, inputs: &[Input]) -> Result<(), String> {
            guard(&self.posted).extend_from_slice(inputs);
            Ok(())
        }
    }

    struct Rig {
        db: Db,
        fake: Arc<Fake>,
        root: PathBuf,
        computer: Computer,
        asked: Mutex<Vec<approvals::Request>>,
    }

    impl Rig {
        fn new(fake: Fake) -> Rig {
            let root = std::env::temp_dir().join(format!("grimoire-computer-test-{}", uuid::Uuid::new_v4()));
            Rig { db: setup(), fake: Arc::new(fake), root, computer: Computer::default(), asked: Mutex::default() }
        }

        async fn call(&self, caller: &str, tool: &str, args: Value, answer: Decision) -> Result<String, String> {
            let notify = || {};
            let env = Env { db: &self.db, desktop: self.fake.clone(), root: &self.root, notify: &notify };
            run(&env, &self.computer, caller, tool, args, |q| {
                guard(&self.asked).push(q);
                async move { answer }
            })
            .await
        }

        fn posted(&self) -> Vec<Input> {
            guard(&self.fake.posted).clone()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn switch_is_off_by_default_and_hides_the_tools() {
        let db = setup();
        assert!(!enabled(&db, "r1").unwrap());
        assert!(definitions(&db, "r1").is_empty());
        set_enabled(&db, "r1", true).unwrap();
        set_enabled(&db, "r1", true).unwrap();
        let names: Vec<String> = definitions(&db, "r1").iter().map(|d| d["name"].as_str().unwrap().into()).collect();
        assert_eq!(names, TOOL_NAMES);
        assert_eq!(enabled_ids(&db).unwrap(), ["r1"]);
        assert!(definitions(&db, "w1").is_empty());
        assert!(definitions(&db, "r1~chat-1").is_empty(), "a side conversation never gets control");
        set_enabled(&db, "r1", false).unwrap();
        assert!(definitions(&db, "r1").is_empty());

        db.insert_agent(&agent("s1", "Remote", Some("me@studio.local"))).unwrap();
        assert!(set_enabled(&db, "s1", true).unwrap_err().contains("on this Mac"));
        assert!(set_enabled(&db, "ghost", true).is_err());
        set_enabled(&db, "r1", true).unwrap();
        db.delete_agent("r1").unwrap();
        assert!(enabled_ids(&db).unwrap().is_empty(), "the switch goes with the familiar");
    }

    #[tokio::test]
    async fn refuses_before_asking_when_off_or_elsewhere() {
        let rig = Rig::new(Fake::default());
        let off = rig.call("r1", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await;
        assert!(off.unwrap_err().contains("off for Researcher"));
        assert!(rig.call("ghost", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await.is_err());
        set_enabled(&rig.db, "r1", true).unwrap();
        assert!(rig.call("r1~chat", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await.unwrap_err().contains("own chat"));
        assert!(rig.call("peer:mac:r1", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await.is_err());
        assert!(rig.call("r1", "computer_hack", json!({}), Decision::Once).await.is_err());
        assert!(guard(&rig.asked).is_empty());
        assert!(rig.posted().is_empty());
    }

    #[tokio::test]
    async fn asks_once_per_session_and_a_denial_does_nothing() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        let denied = rig.call("r1", "computer_click", json!({ "x": 10, "y": 20 }), Decision::Deny).await;
        assert_eq!(denied.unwrap_err(), NOT_ALLOWED);
        assert!(rig.posted().is_empty());
        assert!(rig.computer.view().is_none());

        let clicked = rig.call("r1", "computer_click", json!({ "x": 10.4, "y": 20 }), Decision::Once).await.unwrap();
        assert!(clicked.starts_with("Clicked at (10, 20).") && clicked.contains("In front: Notes"), "{clicked}");
        rig.call("r1", "computer_key", json!({ "keys": "cmd+s" }), Decision::Deny).await.unwrap();
        assert_eq!(guard(&rig.asked).len(), 2, "the second action in a session doesn't ask again");
        assert_eq!(guard(&rig.asked)[1].kind, "computer");
        assert!(!guard(&rig.asked)[1].can_remember);
        assert_eq!(rig.posted(), [Input::Click { x: 10.0, y: 20.0, button: Button::Left, count: 1 }, Input::Key { code: 0x01, flags: COMMAND }]);
        let view = rig.computer.view().unwrap();
        assert_eq!(view.log.len(), 2);
        assert!(view.log.iter().all(|e| e.ok));

        // Another familiar waits its turn.
        set_enabled(&rig.db, "w1", true).unwrap();
        assert!(rig.call("w1", "computer_key", json!({ "keys": "return" }), Decision::Once).await.unwrap_err().contains("Researcher is controlling"));

        assert_eq!(rig.call("r1", "computer_release", json!({}), Decision::Once).await.unwrap(), "You handed the Mac back.");
        assert!(rig.computer.view().is_none());
        rig.call("r1", "computer_key", json!({ "keys": "return" }), Decision::Once).await.unwrap();
        assert_eq!(guard(&rig.asked).len(), 3, "after a release the next action asks again");
    }

    #[tokio::test]
    async fn fails_closed_when_revoked_stopped_or_taken_over() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.unwrap();

        guard(&rig.computer.current).as_mut().unwrap().person = true;
        assert_eq!(rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.unwrap_err(), TAKEN_OVER);
        guard(&rig.computer.current).as_mut().unwrap().person = false;

        set_enabled(&rig.db, "r1", false).unwrap();
        assert!(rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.is_err());
        // Turned off between the check and the action: the action is refused and the session ends.
        set_enabled(&rig.db, "r1", true).unwrap();
        let id = guard(&rig.computer.current).as_ref().unwrap().id;
        set_enabled(&rig.db, "r1", false).unwrap();
        assert!(rig.computer.still_ours(&rig.db, &rig.root, id, "r1").unwrap_err().contains("turned computer control off"));
        assert!(rig.computer.view().is_none());
        assert_eq!(rig.posted().len(), 1);

        // Stopped while the request waited.
        set_enabled(&rig.db, "r1", true).unwrap();
        let notify = || {};
        let env = Env { db: &rig.db, desktop: rig.fake.clone(), root: &rig.root, notify: &notify };
        let stopped = run(&env, &rig.computer, "r1", "computer_key", json!({ "keys": "tab" }), |_| {
            rig.computer.end(&rig.root, None);
            async { Decision::Once }
        })
        .await;
        assert_eq!(stopped.unwrap_err(), STOPPED);
        assert_eq!(rig.posted().len(), 1);
    }

    #[tokio::test]
    async fn ending_a_turn_requires_a_new_decision_for_the_same_familiar() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.unwrap();
        assert!(!rig.computer.end(&rig.root, Some("w1")));
        assert!(rig.computer.end(&rig.root, Some("r1")));
        assert!(rig.call("r1", "computer_key", json!({ "keys": "return" }), Decision::Deny).await.is_err());
        assert_eq!(guard(&rig.asked).len(), 2);
        assert_eq!(rig.posted().len(), 1);
    }

    #[tokio::test]
    async fn ends_an_idle_session() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.unwrap();
        guard(&rig.computer.current).as_mut().unwrap().last_used = Instant::now() - IDLE - Duration::from_secs(1);
        rig.call("r1", "computer_key", json!({ "keys": "tab" }), Decision::Once).await.unwrap();
        assert_eq!(guard(&rig.asked).len(), 2);
    }

    #[tokio::test]
    async fn keeps_input_off_grimoire_and_away_from_approvals() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        let on_grimoire = rig.call("r1", "computer_click", json!({ "x": 1200, "y": 300 }), Decision::Once).await;
        assert!(on_grimoire.unwrap_err().contains("Grimoire's own window"));
        assert!(rig.call("r1", "computer_click", json!({ "x": 1440, "y": 10 }), Decision::Once).await.unwrap_err().contains("off the main display"));
        assert!(rig.call("r1", "computer_click", json!({ "x": -1, "y": 10 }), Decision::Once).await.is_err());
        assert!(rig.call("r1", "computer_click", json!({ "x": "a", "y": 10 }), Decision::Once).await.is_err());
        assert!(rig.call("r1", "computer_scroll", json!({ "x": 1100, "y": 200, "direction": "down" }), Decision::Once).await.is_err());

        rig.fake.grimoire_front.store(true, Ordering::Relaxed);
        assert_eq!(rig.call("r1", "computer_type", json!({ "text": "hi" }), Decision::Once).await.unwrap_err(), GRIMOIRE_IN_FRONT);
        assert_eq!(rig.call("r1", "computer_key", json!({ "keys": "return" }), Decision::Once).await.unwrap_err(), GRIMOIRE_IN_FRONT);
        rig.fake.grimoire_front.store(false, Ordering::Relaxed);

        rig.fake.approval.store(true, Ordering::Relaxed);
        assert_eq!(rig.call("r1", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await.unwrap_err(), APPROVAL_WAITING);
        rig.fake.approval.store(false, Ordering::Relaxed);

        for name in ["Grimoire", "grimoire.app", "/Applications/Evil.app", "-n", "", ".hidden"] {
            assert!(rig.call("r1", "computer_launch", json!({ "app": name }), Decision::Once).await.is_err(), "{name}");
        }
        assert!(rig.call("r1", "computer_inspect", json!({ "app": "Grimoire" }), Decision::Once).await.is_err());
        assert!(rig.posted().is_empty());
        assert!(guard(&rig.fake.launched).is_empty());
        let view = rig.computer.view().unwrap();
        assert!(view.log.iter().all(|e| !e.ok));

        rig.call("r1", "computer_launch", json!({ "app": " Safari.app " }), Decision::Once).await.unwrap();
        assert_eq!(*guard(&rig.fake.launched), ["Safari"]);
    }

    #[tokio::test]
    async fn needs_accessibility_for_input() {
        let rig = Rig::new(Fake { no_accessibility: true, ..Fake::default() });
        set_enabled(&rig.db, "r1", true).unwrap();
        assert_eq!(rig.call("r1", "computer_click", json!({ "x": 10, "y": 10 }), Decision::Once).await.unwrap_err(), ACCESSIBILITY);
        assert_eq!(rig.call("r1", "computer_inspect", json!({}), Decision::Once).await.unwrap_err(), ACCESSIBILITY);
        // A screenshot needs Screen Recording only.
        let shot = rig.call("r1", "computer_screenshot", json!({}), Decision::Once).await.unwrap();
        let path = screenshot_path(&rig.root, "r1");
        assert!(shot.contains(&path.display().to_string()) && shot.contains("1440 by 900"), "{shot}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "jpeg 1440");
        assert!(guard(&rig.computer.frame).is_some());
        rig.call("r1", "computer_release", json!({}), Decision::Once).await.unwrap();
        assert!(!path.exists(), "screenshots go when the session ends");
        assert!(guard(&rig.computer.frame).is_none());
    }

    #[tokio::test]
    async fn types_scrolls_and_double_clicks() {
        let rig = Rig::new(Fake::default());
        set_enabled(&rig.db, "r1", true).unwrap();
        rig.call("r1", "computer_type", json!({ "text": "hi\nyo" }), Decision::Once).await.unwrap();
        rig.call("r1", "computer_scroll", json!({ "x": 5, "y": 6, "direction": "up", "amount": 3 }), Decision::Once).await.unwrap();
        rig.call("r1", "computer_click", json!({ "x": 5, "y": 6, "button": "right", "double": true }), Decision::Once).await.unwrap();
        assert!(rig.call("r1", "computer_scroll", json!({ "x": 5, "y": 6, "direction": "up", "amount": 99 }), Decision::Once).await.is_err());
        assert!(rig.call("r1", "computer_click", json!({ "x": 5, "y": 6, "button": "middle" }), Decision::Once).await.is_err());
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            rig.posted(),
            [
                Input::Text(units("hi")),
                Input::Key { code: RETURN, flags: 0 },
                Input::Text(units("yo")),
                Input::Scroll { x: 5.0, y: 6.0, lines_down: -3, lines_right: 0 },
                Input::Click { x: 5.0, y: 6.0, button: Button::Right, count: 2 },
            ]
        );
    }

    #[test]
    fn parses_keys_and_shortcuts() {
        assert_eq!(parse_keys("Return").unwrap(), (RETURN, 0));
        assert_eq!(parse_keys("cmd+shift+t").unwrap(), (0x11, COMMAND | SHIFT));
        assert_eq!(parse_keys("ctrl+option+a").unwrap(), (0x00, CONTROL | OPTION));
        assert_eq!(parse_keys("cmd+c").unwrap(), (0x08, COMMAND));
        assert_eq!(parse_keys("f5").unwrap(), (0x60, 0));
        assert_eq!(parse_keys("cmd+1").unwrap(), (0x12, COMMAND));
        assert_eq!(parse_keys("cmd+,").unwrap(), (0x2B, COMMAND));
        assert_eq!(parse_keys("cmd+`").unwrap(), (0x32, COMMAND));
        assert_eq!(parse_keys("cmd++").unwrap(), (0x18, COMMAND | SHIFT));
        assert_eq!(parse_keys("cmd+=").unwrap(), (0x18, COMMAND));
        for bad in ["", "f13", "hyper+a", "cmd+", "ab", "é", "cmd+shift"] {
            assert!(parse_keys(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn splits_text_into_whole_chunks() {
        let inputs = type_inputs(&format!("{}🙂\tok", "a".repeat(19))).unwrap();
        assert_eq!(inputs.len(), 4);
        assert_eq!(inputs[0], Input::Text("a".repeat(19).encode_utf16().collect()), "the emoji's surrogate pair isn't split");
        assert_eq!(inputs[1], Input::Text("🙂".encode_utf16().collect()));
        assert_eq!(inputs[2], Input::Key { code: TAB, flags: 0 });
        assert!(type_inputs("").is_err());
        assert!(type_inputs("a\u{7}b").is_err());
        assert!(type_inputs(&"x".repeat(TYPE_LIMIT + 1)).is_err());
        assert_eq!(type_inputs("a\r\nb").unwrap().len(), 3);
    }

    #[test]
    fn formats_what_an_app_shows() {
        let found = json!({
            "app": "Notes",
            "windows": [{ "name": "Shopping", "x": 100, "y": 50, "w": 800, "h": 600 }],
            "elements": [
                { "role": "AXButton", "label": "New Note", "x": 120, "y": 60, "w": 30, "h": 20 },
                { "role": "AXTextArea", "label": "", "x": 300, "y": 100, "w": 500, "h": 501 }
            ]
        });
        assert_eq!(
            format_inspect(&found),
            "App: Notes\nWindow \"Shopping\" at (100, 50), 800 by 600\n\n[1] button \"New Note\" at (135, 70)\n[2] text area at (550, 351)"
        );
        assert!(format_inspect(&json!({ "missing": "Pages" })).contains("No running app is called \"Pages\""));
        assert_eq!(format_inspect(&json!({ "app": null })), "No app is in front.");
        assert!(format_inspect(&json!({ "app": "X", "windows": [], "elements": [], "more": true })).contains("more controls"));
        assert_eq!(role_name("AXPopUpButton"), "pop up button");
    }

    #[test]
    fn keeps_screenshots_inside_the_root() {
        let root = Path::new("/data/computer");
        assert_eq!(familiar_dir(root, "../../etc"), root.join("______etc"));
        assert_eq!(screenshot_path(root, "a/b"), root.join("a_b/screen.jpg"));
    }
}
