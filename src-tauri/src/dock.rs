use crate::db::Db;
use crate::AppState;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "dock";
const MARGIN: f64 = 6.0;
/// The least width of a tucked-away dock beside the Mac's own. The pointer can't stop against it there, only cross it.
const BESIDE_MAC_DOCK: f64 = 12.0;
/// The familiars left out of the dock, as a JSON list of ids. New familiars show until you hide them.
const HIDDEN: &str = "dock_hidden";
/// The familiars in the dock, in the order they were dragged into. Ones not listed keep their creation order, after these.
const ORDER: &str = "dock_order";
/// Whether the rail tucks away at the screen edge until the pointer comes back.
const AUTOHIDE: &str = "dock_autohide";

fn list(db: &Db, key: &str) -> Vec<String> {
    db.setting(key).ok().flatten().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Saves a list of familiar ids for the dock, once each and only ones that still exist.
fn save_list(db: &Db, key: &str, ids: &[String]) -> Result<Vec<String>, String> {
    let agents = db.list_agents()?;
    let mut kept: Vec<String> = Vec::new();
    for id in ids {
        if agents.iter().any(|a| &a.id == id) && !kept.contains(id) {
            kept.push(id.clone());
        }
    }
    db.set_setting(key, &serde_json::to_string(&kept).map_err(|e| e.to_string())?)?;
    Ok(kept)
}

pub fn hidden(db: &Db) -> Vec<String> {
    list(db, HIDDEN)
}

/// Saves which familiars the dock leaves out.
pub fn save_hidden(db: &Db, ids: &[String]) -> Result<Vec<String>, String> {
    save_list(db, HIDDEN, ids)
}

#[tauri::command]
pub fn dock_hidden(state: State<AppState>) -> Vec<String> {
    hidden(&state.db)
}

#[tauri::command]
pub fn set_dock_hidden(app: AppHandle, state: State<AppState>, ids: Vec<String>) -> Result<Vec<String>, String> {
    let saved = save_hidden(&state.db, &ids)?;
    let _ = app.emit("dock_hidden", &saved);
    Ok(saved)
}

#[tauri::command]
pub fn dock_order(state: State<AppState>) -> Vec<String> {
    list(&state.db, ORDER)
}

#[tauri::command]
pub fn set_dock_order(state: State<AppState>, ids: Vec<String>) -> Result<Vec<String>, String> {
    save_list(&state.db, ORDER, &ids)
}

#[tauri::command]
pub fn dock_autohide(state: State<AppState>) -> bool {
    state.db.setting(AUTOHIDE).ok().flatten().as_deref() == Some("true")
}

#[tauri::command]
pub fn set_dock_autohide(state: State<AppState>, on: bool) -> Result<(), String> {
    state.db.set_setting(AUTOHIDE, if on { "true" } else { "false" })
}

/// Shows a dragged familiar under the pointer until the mouse button comes up. `picture` is a base64 PNG,
/// and `x` and `y` are where in it the familiar was grabbed.
#[tauri::command]
pub fn dock_carry(app: AppHandle, picture: String, size: f64, x: f64, y: f64) -> Result<(), String> {
    let png = STANDARD.decode(picture).map_err(|e| e.to_string())?;
    app.run_on_main_thread(move || carry::lift(&png, size, x, y)).map_err(|e| e.to_string())
}

/// Takes the dock off the screen while it has no familiars to show. Its next resize brings it back.
#[tauri::command]
pub fn dock_hide(app: AppHandle) -> Result<(), String> {
    match app.get_webview_window(LABEL) {
        Some(window) => window.hide().map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    Right,
}

impl Edge {
    pub fn parse(value: &str) -> Option<Edge> {
        match value {
            "left" => Some(Edge::Left),
            "right" => Some(Edge::Right),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Whether the Mac's Dock takes up part of `screen` between the area left for windows and `edge`.
fn beside_mac_dock(edge: Edge, area: Area, screen: Area) -> bool {
    match edge {
        Edge::Left => area.x - screen.x > 1.0,
        Edge::Right => (screen.x + screen.width) - (area.x + area.width) > 1.0,
    }
}

pub fn place(edge: Edge, area: Area, width: f64, height: f64, margin: f64) -> (f64, f64, f64, f64) {
    let width = width.min(area.width - margin * 2.0).max(1.0);
    let height = height.min(area.height - margin * 2.0).max(1.0);
    let x = match edge {
        Edge::Left => area.x + margin,
        Edge::Right => area.x + area.width - width - margin,
    };
    let y = area.y + (area.height - height) / 2.0;
    (x, y, width, height)
}

#[derive(Default)]
pub struct Dock {
    edge: Mutex<Option<Edge>>,
}

impl Dock {
    pub fn edge(&self) -> Option<Edge> {
        self.edge.lock().ok().and_then(|e| *e)
    }

    pub fn set_edge(&self, app: &AppHandle, edge: Option<Edge>) -> Result<(), String> {
        if let Ok(mut current) = self.edge.lock() {
            *current = edge;
        }
        let existing = app.get_webview_window(LABEL);
        match (edge, existing) {
            (None, Some(window)) => window.close().map_err(|e| e.to_string()),
            (None, None) => Ok(()),
            (Some(edge), Some(window)) => window.emit("dock_edge", edge).map_err(|e| e.to_string()),
            (Some(_), None) => WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
                .title("Grimoire dock")
                // As wide as an open chat, because its page keeps the width it starts with.
                .inner_size(468.0, 160.0)
                .transparent(true)
                .decorations(false)
                .shadow(false)
                .resizable(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .visible_on_all_workspaces(true)
                .focused(false)
                .accept_first_mouse(true)
                // Let the chat take dropped files itself.
                .disable_drag_drop_handler()
                .visible(false)
                .build()
                .and_then(|window| pointer::follow(app, &window))
                .map_err(|e| e.to_string()),
        }
    }

    /// `at_edge` sets the window flush with the screen edge, which a tucked-away dock needs to be found there.
    pub fn resize(&self, app: &AppHandle, width: f64, height: f64, focus: bool, at_edge: bool) -> Result<(), String> {
        let edge = self.edge().ok_or("The dock is off.")?;
        let window = app.get_webview_window(LABEL).ok_or("The dock window is not open.")?;
        let (screen, area) = screen_and_work_area(app, &window)?;
        let margin = if at_edge { 0.0 } else { MARGIN };
        let width = if at_edge && beside_mac_dock(edge, area, screen) { width.max(BESIDE_MAC_DOCK) } else { width };
        frame::set(&window, edge, place(edge, area, width, height, margin)).map_err(|e| e.to_string())?;
        if !window.is_visible().unwrap_or(false) {
            window.show().map_err(|e| e.to_string())?;
        }
        if focus {
            window.set_focus().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

mod frame {
    use super::Edge;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAutoresizingMaskOptions, NSScreen, NSView, NSWindow};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use tauri::WebviewWindow;

    /// Moves and resizes the window in one step, and shows as much of its page as fits. The page never gets
    /// narrower: it redraws a moment after it grows, which would make a dock on the right edge jump.
    pub fn set(window: &WebviewWindow, edge: Edge, (x, y, width, height): (f64, f64, f64, f64)) -> tauri::Result<()> {
        window.with_webview(move |webview| {
            let Some(screen) = MainThreadMarker::new().and_then(|main| NSScreen::screens(main).firstObject()) else { return };
            // SAFETY: this runs on the main thread with the dock's live window and web view.
            let (dock, page) = unsafe { (&*webview.ns_window().cast::<NSWindow>(), &*webview.inner().cast::<NSView>()) };
            let page_width = page.frame().size.width.max(width);
            let left = if edge == Edge::Right { width - page_width } else { 0.0 };
            page.setAutoresizingMask(NSAutoresizingMaskOptions::empty());
            // Tauri measures down from the top of the first screen, and AppKit up from its bottom.
            let origin = NSPoint::new(x, screen.frame().size.height - y - height);
            dock.setFrame_display(NSRect::new(origin, NSSize::new(width, height)), false);
            page.setFrame(NSRect::new(NSPoint::new(left, 0.0), NSSize::new(page_width, height)));
        })
    }
}

/// Tells the dock's page where the pointer is. WebKit sends a page no hover events until its window is
/// the key one, and the dock is almost always beside another app that has the keyboard.
mod pointer {
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker};
    use objc2_app_kit::{NSEvent, NSTrackingArea, NSTrackingAreaOptions, NSView};
    use objc2_foundation::NSRect;
    use std::sync::OnceLock;
    use tauri::{AppHandle, Emitter, WebviewWindow};

    const EVENT: &str = "dock_pointer";

    #[derive(Clone, serde::Serialize)]
    struct Pointed {
        left: f64,
        right: f64,
        bottom: f64,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "GrimoireDockPointer"]
        #[ivars = AppHandle]
        struct Pointer;

        impl Pointer {
            #[unsafe(method(mouseEntered:))]
            fn entered(&self, event: &NSEvent) {
                self.tell(Some(event));
            }

            #[unsafe(method(mouseMoved:))]
            fn moved(&self, event: &NSEvent) {
                self.tell(Some(event));
            }

            #[unsafe(method(mouseExited:))]
            fn exited(&self, _event: &NSEvent) {
                self.tell(None);
            }
        }
    );

    impl Pointer {
        /// How far the pointer is from the window's left, right and bottom edges, or null once it leaves.
        /// Both sides, because the window can change width before its page has caught up.
        fn tell(&self, event: Option<&NSEvent>) {
            let at = event.and_then(|event| {
                let (point, width) = (event.locationInWindow(), event.window(MainThreadMarker::new()?)?.frame().size.width);
                Some(Pointed { left: point.x, right: width - point.x, bottom: point.y })
            });
            let _ = self.ivars().emit_to(super::LABEL, EVENT, at);
        }
    }

    pub fn follow(app: &AppHandle, window: &WebviewWindow) -> tauri::Result<()> {
        // A tracking area doesn't keep its owner alive, so one owner serves every dock window.
        static OWNER: OnceLock<Retained<Pointer>> = OnceLock::new();
        let app = app.clone();
        window.with_webview(move |webview| {
            let owner = OWNER.get_or_init(|| {
                let this = Pointer::alloc().set_ivars(app);
                unsafe { msg_send![super(this), init] }
            });
            let options = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            // SAFETY: this runs on the main thread with the dock's live web view, and the owner is never freed.
            unsafe {
                let area = NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(owner), None);
                (*webview.inner().cast::<NSView>()).addTrackingArea(&area);
            }
        })
    }
}

/// Carries a dragged familiar in a window of its own, since the dock's is only as big as the rail.
mod carry {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSEventType, NSImage, NSImageView, NSPopUpMenuWindowLevel, NSWindow,
        NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};
    use std::cell::RefCell;
    use std::ptr::NonNull;
    use std::sync::Once;

    thread_local! {
        /// The window in hand, and where in it the pointer holds it. Only on the main thread.
        static HELD: RefCell<Option<(Retained<NSWindow>, NSPoint)>> = const { RefCell::new(None) };
    }

    fn under_pointer(grab: NSPoint) -> NSPoint {
        let pointer = NSEvent::mouseLocation();
        NSPoint::new(pointer.x - grab.x, pointer.y - grab.y)
    }

    pub fn lift(png: &[u8], size: f64, x: f64, y: f64) {
        let Some(main) = MainThreadMarker::new() else { return };
        follow_pointer();
        put_down();
        // Let go before the picture was ready.
        if NSEvent::pressedMouseButtons() & 1 == 0 {
            return;
        }
        let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) else { return };
        image.setSize(NSSize::new(size, size));
        // The page measures down from the picture's top, and AppKit up from its bottom.
        let grab = NSPoint::new(x, size - y);
        let frame = NSRect::new(under_pointer(grab), NSSize::new(size, size));
        // SAFETY: this runs on the main thread, and Rust owns the window, so closing it mustn't free it too.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSPopUpMenuWindowLevel);
        window.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
        window.setContentView(Some(&NSImageView::imageViewWithImage(&image, main)));
        window.orderFrontRegardless();
        HELD.set(Some((window, grab)));
    }

    fn put_down() {
        if let Some((window, _)) = HELD.take() {
            window.close();
        }
    }

    /// Watches the mouse for as long as Grimoire runs, since a monitor can't safely remove itself.
    fn follow_pointer() {
        static FOLLOWING: Once = Once::new();
        FOLLOWING.call_once(|| {
            let follow = RcBlock::new(|event: NonNull<NSEvent>| {
                // SAFETY: AppKit hands the monitor a live event.
                if unsafe { event.as_ref() }.r#type() == NSEventType::LeftMouseUp {
                    put_down();
                } else {
                    HELD.with_borrow(|held| {
                        if let Some((window, grab)) = held {
                            window.setFrameOrigin(under_pointer(*grab));
                        }
                    });
                }
                event.as_ptr()
            });
            // SAFETY: the block returns the event it was given.
            let monitor = unsafe {
                NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp, &follow)
            };
            std::mem::forget(monitor);
        });
    }
}

fn screen_and_work_area(app: &AppHandle, dock: &WebviewWindow) -> Result<(Area, Area), String> {
    let main = app.get_webview_window("main").filter(|w| w.is_visible().unwrap_or(false));
    let monitor = main
        .and_then(|w| w.current_monitor().ok().flatten())
        .or_else(|| dock.primary_monitor().ok().flatten())
        .ok_or("No display found for the dock.")?;
    let scale = monitor.scale_factor();
    let area = |position: &PhysicalPosition<i32>, size: &PhysicalSize<u32>| Area {
        x: f64::from(position.x) / scale,
        y: f64::from(position.y) / scale,
        width: f64::from(size.width) / scale,
        height: f64::from(size.height) / scale,
    };
    let work = monitor.work_area();
    Ok((area(monitor.position(), monitor.size()), area(&work.position, &work.size)))
}

/// Whether the main window's page is listening for `open_agent`, and the familiar to open once it is.
struct MainPage {
    ready: bool,
    pending: Option<String>,
}

static MAIN_PAGE: Mutex<MainPage> = Mutex::new(MainPage { ready: false, pending: None });

pub fn show_main(app: &AppHandle, agent_id: Option<String>) -> Result<(), String> {
    let main = match app.get_webview_window("main") {
        Some(main) => main,
        // Gone after a close with nothing to keep it, while a hidden dock or Quick Ask kept Grimoire running.
        None => {
            if let Ok(mut page) = MAIN_PAGE.lock() {
                page.ready = false;
            }
            let config = app.config().app.windows.iter().find(|w| w.label == "main").ok_or("The Grimoire window is missing.")?;
            WebviewWindowBuilder::from_config(app, config).and_then(|b| b.build()).map_err(|e| e.to_string())?
        }
    };
    crate::background::window_shown(app);
    main.show().map_err(|e| e.to_string())?;
    let _ = main.unminimize();
    main.set_focus().map_err(|e| e.to_string())?;
    restore_dock(app);
    if let Some(agent_id) = agent_id {
        // A page still loading would miss the event, so it picks the familiar up from `main_ready`.
        let mut page = MAIN_PAGE.lock().map_err(|_| "window state poisoned")?;
        if page.ready {
            main.emit("open_agent", agent_id).map_err(|e| e.to_string())?;
        } else {
            page.pending = Some(agent_id);
        }
    }
    Ok(())
}

/// Puts a saved dock back on the screen edge, the first time the main window shows.
fn restore_dock(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    if state.dock.edge().is_some() {
        return;
    }
    let saved = state.db.setting(crate::DOCK_EDGE).ok().flatten().and_then(|e| Edge::parse(&e));
    if saved.is_some() {
        if let Err(e) = state.dock.set_edge(app, saved) {
            eprintln!("Couldn't bring the dock back: {e}");
        }
    }
}

/// The main window's page is listening for `open_agent`. Returns the familiar it should open, if a
/// click came in while it was loading.
#[tauri::command]
pub fn main_ready() -> Option<String> {
    let mut page = MAIN_PAGE.lock().ok()?;
    page.ready = true;
    page.pending.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area { x: 0.0, y: 25.0, width: 1512.0, height: 920.0 };

    #[test]
    fn hugs_the_chosen_edge_and_centers_vertically() {
        assert_eq!(place(Edge::Left, SCREEN, 76.0, 200.0, MARGIN), (6.0, 385.0, 76.0, 200.0));
        assert_eq!(place(Edge::Right, SCREEN, 76.0, 200.0, MARGIN), (1430.0, 385.0, 76.0, 200.0));
        // A tucked-away strip sits against the screen edge itself, so the pointer can reach it.
        assert_eq!(place(Edge::Right, SCREEN, 3.0, 200.0, 0.0), (1509.0, 385.0, 3.0, 200.0));
    }

    #[test]
    fn knows_when_the_macs_dock_is_on_its_side() {
        let screen = Area { x: 0.0, y: 0.0, width: 1512.0, height: 945.0 };
        assert!(!beside_mac_dock(Edge::Left, SCREEN, screen) && !beside_mac_dock(Edge::Right, SCREEN, screen));
        let dock_on_right = Area { width: 1438.0, ..SCREEN };
        assert!(beside_mac_dock(Edge::Right, dock_on_right, screen) && !beside_mac_dock(Edge::Left, dock_on_right, screen));
        let dock_on_left = Area { x: 74.0, width: 1438.0, ..SCREEN };
        assert!(beside_mac_dock(Edge::Left, dock_on_left, screen) && !beside_mac_dock(Edge::Right, dock_on_left, screen));
    }

    #[test]
    fn keeps_the_rail_in_place_when_the_panel_opens() {
        let (closed_x, closed_y, closed_w, closed_h) = place(Edge::Right, SCREEN, 76.0, 200.0, MARGIN);
        let (open_x, open_y, open_w, open_h) = place(Edge::Right, SCREEN, 480.0, 600.0, MARGIN);
        assert_eq!(closed_x + closed_w, open_x + open_w);
        assert_eq!(closed_y + closed_h / 2.0, open_y + open_h / 2.0);
    }

    #[test]
    fn remembers_hidden_familiars_once_and_only_real_ones() {
        let db = Db::open_in_memory().unwrap();
        for id in ["a", "b"] {
            let agent = crate::db::Agent {
                id: id.into(),
                name: id.into(),
                provider: crate::db::Provider::Claude,
                model: None,
                workspace: format!("/tmp/{id}"),
                access: crate::db::Access::Workspace,
                session_id: None,
                avatar: crate::db::Avatar::for_seed(id),
                effort: None,
                active_model: None,
                coven_id: None,
                host: None,
                created_at: 0,
            };
            db.insert_agent(&agent).unwrap();
        }
        assert!(hidden(&db).is_empty(), "every familiar shows at first");
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(save_hidden(&db, &ids(&["b", "gone", "b", "a"])).unwrap(), ids(&["b", "a"]));
        assert_eq!(hidden(&db), ids(&["b", "a"]));
        assert!(save_hidden(&db, &[]).unwrap().is_empty());
    }

    #[test]
    fn never_grows_past_the_screen() {
        let small = Area { x: 1512.0, y: 0.0, width: 400.0, height: 300.0 };
        let (x, y, w, h) = place(Edge::Left, small, 480.0, 600.0, MARGIN);
        assert_eq!((w, h), (388.0, 288.0));
        assert_eq!((x, y), (1518.0, 6.0));
    }
}
