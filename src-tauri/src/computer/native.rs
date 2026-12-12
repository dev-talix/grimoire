//! The Mac side of computer control: CoreGraphics for input and the display, `screencapture` and
//! `sips` for screenshots, `open` for apps, and System Events, through JavaScript for Automation, for
//! reading an app's windows and controls.

use super::{Button, Input, Permissions, Rect, ACCESSIBILITY, AUTOMATION, SCREEN_RECORDING};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type CGEventRef = *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGPreflightScreenCaptureAccess() -> u8;
    fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, point: CGPoint, button: u32) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, wheel1: i32, wheel2: i32, wheel3: i32) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(event: CGEventRef, length: usize, chars: *const u16);
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: CGEventRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
}

const HID_TAP: u32 = 0;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOUSE_MOVED: u32 = 5;
const CLICK_STATE: u32 = 1;
const SCROLL_LINES: u32 = 1;
/// Gives each app time to take one event before the next.
const BETWEEN: Duration = Duration::from_millis(15);

/// Checks only. Grimoire never asks macOS to show its permission prompts from here.
pub fn permissions() -> Permissions {
    // SAFETY: both take no arguments and only read this process's access.
    unsafe { Permissions { accessibility: AXIsProcessTrusted() != 0, screen_recording: CGPreflightScreenCaptureAccess() != 0 } }
}

pub fn main_display() -> Rect {
    // SAFETY: plain value calls with no pointers.
    let bounds = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    Rect { x: bounds.origin.x, y: bounds.origin.y, width: bounds.size.width, height: bounds.size.height }
}

/// One CoreGraphics event, released when dropped.
struct Event(CGEventRef);

impl Event {
    fn new(event: CGEventRef) -> Result<Event, String> {
        if event.is_null() {
            Err("macOS couldn't make the input event.".into())
        } else {
            Ok(Event(event))
        }
    }

    fn post(self) {
        // SAFETY: self.0 is a live event this value owns.
        unsafe { CGEventPost(HID_TAP, self.0) };
        std::thread::sleep(BETWEEN);
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the event was created above and is released once, here.
        unsafe { CFRelease(self.0 as *const c_void) };
    }
}

fn mouse(kind: u32, x: f64, y: f64, button: u32) -> Result<Event, String> {
    // SAFETY: a null source is allowed; the point is passed by value.
    Event::new(unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, CGPoint { x, y }, button) })
}

fn key(code: u16, down: bool, flags: u64) -> Result<Event, String> {
    // SAFETY: a null source is allowed.
    let event = Event::new(unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), code, down) })?;
    // SAFETY: the event is live.
    unsafe { CGEventSetFlags(event.0, flags) };
    Ok(event)
}

pub fn post(inputs: &[Input]) -> Result<(), String> {
    for input in inputs {
        match input {
            Input::Click { x, y, button, count } => {
                let (down, up, number) = match button {
                    Button::Left => (LEFT_DOWN, LEFT_UP, 0),
                    Button::Right => (RIGHT_DOWN, RIGHT_UP, 1),
                };
                mouse(MOUSE_MOVED, *x, *y, number)?.post();
                for n in 1..=*count {
                    for kind in [down, up] {
                        let event = mouse(kind, *x, *y, number)?;
                        // SAFETY: the event is live.
                        unsafe { CGEventSetIntegerValueField(event.0, CLICK_STATE, n.into()) };
                        event.post();
                    }
                }
            }
            Input::Scroll { x, y, lines_down, lines_right } => {
                mouse(MOUSE_MOVED, *x, *y, 0)?.post();
                // Positive wheel values scroll up and left.
                // SAFETY: a null source is allowed; the counts match the two wheels given.
                Event::new(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), SCROLL_LINES, 2, -lines_down, -lines_right, 0) })?.post();
            }
            Input::Text(units) => {
                for down in [true, false] {
                    let event = key(0, down, 0)?;
                    // SAFETY: the event is live and units outlives the call.
                    unsafe { CGEventKeyboardSetUnicodeString(event.0, units.len(), units.as_ptr()) };
                    event.post();
                }
            }
            Input::Key { code, flags } => {
                key(*code, true, *flags)?.post();
                key(*code, false, *flags)?.post();
            }
        }
    }
    Ok(())
}

/// Runs `program` and returns its output, or its first error line. Stops it after `wait`.
fn run(program: &str, args: &[&str], wait: Duration) -> Result<String, String> {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Grimoire couldn't start {program}: {e}"))?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = match rx.recv_timeout(wait) {
        Ok(out) => out.map_err(|e| e.to_string())?,
        Err(_) => {
            // SAFETY: signals only the child this call started.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            return Err(format!("{program} took longer than {} seconds.", wait.as_secs()));
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("it failed without saying why").trim();
        return Err(line.chars().take(300).collect());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn screenshot(path: &Path, width: u32) -> Result<(), String> {
    let path = path.to_str().ok_or("The screenshot folder has an unusual name.")?;
    run("/usr/sbin/screencapture", &["-x", "-m", "-t", "jpg", path], Duration::from_secs(15)).map_err(|e| {
        if e.contains("could not create image") {
            SCREEN_RECORDING.to_string()
        } else {
            format!("The screenshot failed: {e}")
        }
    })?;
    // One pixel per screen point, so the familiar's pixel coordinates are click coordinates.
    run("/usr/bin/sips", &["-s", "formatOptions", "70", "--resampleWidth", &width.to_string(), path], Duration::from_secs(15))
        .map_err(|e| format!("Couldn't resize the screenshot: {e}"))?;
    Ok(())
}

pub fn launch(app: &str) -> Result<(), String> {
    run("/usr/bin/open", &["-a", app], Duration::from_secs(20)).map(|_| ()).map_err(|e| {
        if e.contains("Unable to find application") {
            format!("There's no app called \"{app}\" on this Mac.")
        } else {
            format!("{app} didn't open: {e}")
        }
    })
}

/// What an osascript error means for the familiar.
fn script_error(error: String) -> String {
    if error.contains("-1743") {
        AUTOMATION.into()
    } else if error.contains("-25211") || error.contains("-1719") || error.contains("assistive access") {
        ACCESSIBILITY.into()
    } else {
        format!("System Events didn't answer: {error}")
    }
}

fn osascript(script: &str, input: &Value, wait: Duration) -> Result<String, String> {
    run("/usr/bin/osascript", &["-l", "JavaScript", "-e", script, &input.to_string()], wait).map_err(script_error)
}

/// Lists windows and controls, a level at a time: each level's roles, names, and frames come back in
/// one Apple event apiece, which keeps a big window to a few seconds.
pub const INSPECT: &str = r#"
function run(argv) {
  var a = JSON.parse(argv[0]);
  var se = Application('System Events');
  var procs = a.app ? se.applicationProcesses.whose({ name: a.app })() : se.applicationProcesses.whose({ frontmost: true })();
  if (!procs.length) return JSON.stringify(a.app ? { missing: a.app } : { app: null });
  var proc = procs[0];
  var out = { app: proc.name(), windows: [], elements: [], more: false };
  var get = function (list, attr) { try { return list[attr]() || []; } catch (e) { return []; } };
  var DIG = ['AXGroup', 'AXScrollArea', 'AXSplitGroup', 'AXToolbar', 'AXTabGroup', 'AXLayoutArea', 'AXSheet', 'AXDrawer', 'AXWebArea', 'AXList', 'AXOutline', 'AXTable', 'AXRow', 'AXCell', 'AXBrowser', 'AXPopover', 'AXRadioGroup'];
  var ACT = ['AXButton', 'AXCheckBox', 'AXRadioButton', 'AXPopUpButton', 'AXMenuButton', 'AXComboBox', 'AXTextField', 'AXTextArea', 'AXSearchField', 'AXSecureTextField', 'AXSlider', 'AXLink', 'AXTab', 'AXDisclosureTriangle', 'AXIncrementor'];
  function walk(parent, depth) {
    var els = parent.uiElements;
    var roles = get(els, 'role');
    if (!roles.length) return;
    var names = get(els, 'name'), descs = get(els, 'description'), values = get(els, 'value'), pos = get(els, 'position'), sizes = get(els, 'size');
    for (var i = 0; i < roles.length; i++) {
      if (out.elements.length >= a.limit) { out.more = true; return; }
      var p = pos[i], s = sizes[i];
      var label = names[i] || descs[i] || (typeof values[i] === 'string' ? values[i] : '') || '';
      if (p && s && s[0] > 0 && s[1] > 0 && (label || ACT.indexOf(roles[i]) >= 0)) {
        out.elements.push({ role: roles[i], label: String(label).slice(0, 200), x: p[0], y: p[1], w: s[0], h: s[1] });
      }
      if (depth < a.depth && DIG.indexOf(roles[i]) >= 0) walk(els[i], depth + 1);
    }
  }
  var wins = proc.windows;
  var wn = get(wins, 'name'), wp = get(wins, 'position'), ws = get(wins, 'size');
  for (var i = 0; i < wn.length; i++) {
    if (wp[i] && ws[i]) out.windows.push({ name: wn[i] || '', x: wp[i][0], y: wp[i][1], w: ws[i][0], h: ws[i][1] });
    if (!out.more) walk(wins[i], 0);
  }
  return JSON.stringify(out);
}
"#;

const FRONT: &str = r#"
function run() {
  var p = Application('System Events').applicationProcesses.whose({ frontmost: true })();
  if (!p.length) return '{}';
  var title = '';
  try { var w = p[0].windows(); if (w.length) title = w[0].name() || ''; } catch (e) {}
  return JSON.stringify({ app: p[0].name(), window: title });
}
"#;

pub fn inspect(app: Option<&str>, limit: usize) -> Result<Value, String> {
    let text = osascript(INSPECT, &json!({ "app": app, "limit": limit, "depth": 8 }), Duration::from_secs(20))?;
    serde_json::from_str(text.trim()).map_err(|e| format!("System Events answered in a way Grimoire didn't expect: {e}"))
}

pub fn front() -> Option<String> {
    let text = osascript(FRONT, &json!({}), Duration::from_secs(5)).ok()?;
    let found: Value = serde_json::from_str(text.trim()).ok()?;
    let app = found.get("app")?.as_str()?;
    match found.get("window").and_then(Value::as_str).filter(|w| !w.is_empty()) {
        Some(window) => Some(format!("{app}, \"{}\"", super::clip(window, super::LABEL_LIMIT))),
        None => Some(app.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_permission_errors() {
        assert_eq!(script_error("execution error: Not authorized to send Apple events to System Events. (-1743)".into()), AUTOMATION);
        assert_eq!(script_error("execution error: osascript is not allowed assistive access. (-25211)".into()), ACCESSIBILITY);
        assert!(script_error("timed out".into()).starts_with("System Events didn't answer"));
    }

    /// Compiles the scripts without running them, so nothing touches System Events.
    #[test]
    fn scripts_compile() {
        let dir = std::env::temp_dir().join(format!("grimoire-computer-scripts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, script) in [("inspect", INSPECT), ("front", FRONT)] {
            let source = dir.join(format!("{name}.js"));
            std::fs::write(&source, script).unwrap();
            let out = dir.join(format!("{name}.scpt"));
            run("/usr/bin/osacompile", &["-l", "JavaScript", "-o", out.to_str().unwrap(), source.to_str().unwrap()], Duration::from_secs(30))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
