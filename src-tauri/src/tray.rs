//! The menu bar item: Grimoire's seal, the number of familiars working beside it, and a menu of
//! familiars with their faces and what's new with them. Settings, General can hide it.

use crate::db::{Agent, Db};
use crate::quick::{Action, Quick};
use base64::{engine::general_purpose::STANDARD, Engine};
use objc2::msg_send;
use objc2_app_kit::NSMenu;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Listener, Manager, State};

/// The settings key; "hidden" hides the item.
const KEY: &str = "menu_bar";
const ID: &str = "grimoire";
const POINT: &str = "point";
const OPEN: &str = "open";
const QUIT: &str = "quit";
const AGENT: &str = "agent:";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Status {
    Working,
    NewReply,
    Idle,
}

/// Only a familiar with something going on says so, which makes it stand out from the idle ones.
fn label(name: &str, status: Status) -> String {
    match status {
        Status::Working => format!("{name} · Working"),
        Status::NewReply => format!("{name} · New reply"),
        Status::Idle => name.into(),
    }
}

/// The face with a dot in its lower right corner, green while working and blue for a new reply.
fn with_status(face: &Image, status: Status) -> Image<'static> {
    let mut rgba = face.rgba().to_vec();
    let color = match status {
        Status::Working => [48, 209, 88],
        Status::NewReply => [10, 132, 255],
        Status::Idle => return Image::new_owned(rgba, face.width(), face.height()),
    };
    // In points: macOS draws the face 18 tall.
    let point = f64::from(face.height()) / 18.0;
    let (center, radius, gap) = (14.0 * point, 3.5 * point, 1.25 * point);
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % face.width(), i as u32 / face.width());
        let away = (f64::from(x) + 0.5 - center).hypot(f64::from(y) + 0.5 - center);
        let dot = (radius - away + 0.5).clamp(0.0, 1.0);
        if dot > 0.0 {
            pixel[..3].copy_from_slice(&color);
            pixel[3] = (dot * 255.0) as u8;
        } else {
            // A clear ring keeps the dot apart from a face of the same color.
            pixel[3] = (f64::from(pixel[3]) * (away - radius - gap + 0.5).clamp(0.0, 1.0)) as u8;
        }
    }
    Image::new_owned(rgba, face.width(), face.height())
}

/// Shown beside the icon: how many familiars are working, or nothing.
fn title(working: usize) -> Option<String> {
    (working > 0).then(|| working.to_string())
}

fn tooltip(working: usize) -> String {
    match working {
        0 => "Grimoire".into(),
        1 => "Grimoire, 1 familiar working".into(),
        n => format!("Grimoire, {n} familiars working"),
    }
}

#[derive(Default)]
struct Seen {
    busy: HashSet<String>,
    unread: HashSet<String>,
    /// The familiar whose chat the main window shows.
    open: Option<String>,
}

impl Seen {
    fn status(&self, id: &str) -> Status {
        if self.busy.contains(id) {
            Status::Working
        } else if self.unread.contains(id) {
            Status::NewReply
        } else {
            Status::Idle
        }
    }

    /// A finished turn is new unless its chat is open in a window that's in front, like the sidebar.
    fn finished(&mut self, id: &str, main_in_front: bool) {
        self.busy.remove(id);
        if !(main_in_front && self.open.as_deref() == Some(id)) {
            self.unread.insert(id.to_string());
        }
    }
}

pub struct Tray {
    db: Arc<Db>,
    seen: Mutex<Seen>,
    /// Each familiar's face, drawn by the main window's page.
    faces: Mutex<HashMap<String, Image<'static>>>,
    icon: Mutex<Option<TrayIcon>>,
}

pub fn visible(db: &Db) -> bool {
    db.setting(KEY).ok().flatten().as_deref() != Some("hidden")
}

pub fn install(app: &AppHandle, db: Arc<Db>) {
    let show = visible(&db);
    app.manage(Tray { db, seen: Mutex::default(), faces: Mutex::default(), icon: Mutex::default() });
    if show {
        if let Err(e) = set_visible(app, true) {
            eprintln!("The menu bar item is off: {e}");
        }
    }
    let handle = app.clone();
    app.listen_any("agents_changed", move |_| refresh(&handle));
}

fn set_visible(app: &AppHandle, show: bool) -> Result<(), String> {
    let tray = app.state::<Tray>();
    let mut icon = tray.icon.lock().map_err(|_| "menu bar state poisoned")?;
    match (show, icon.as_ref()) {
        (true, None) => {
            let built = TrayIconBuilder::with_id(ID)
                .icon(Image::from_bytes(icon_png(app)).map_err(|e| e.to_string())?)
                .icon_as_template(true)
                .tooltip("Grimoire")
                .menu(&Menu::new(app).map_err(|e| e.to_string())?)
                .on_menu_event(on_menu)
                .build(app)
                .map_err(|e| e.to_string())?;
            *icon = Some(built);
        }
        (false, Some(_)) => {
            // Dropping the last handle doesn't remove it; the app's tray list keeps one.
            if let Some(old) = icon.take() {
                let _ = old.set_visible(false);
                app.remove_tray_by_id(old.id());
            }
        }
        _ => {}
    }
    drop(icon);
    refresh(app);
    Ok(())
}

/// macOS draws the icon 18 points tall, so the 36 px one is for Retina screens.
fn icon_png(app: &AppHandle) -> &'static [u8] {
    let scale = app.primary_monitor().ok().flatten().map_or(2.0, |m| m.scale_factor());
    if scale > 1.0 {
        include_bytes!("../icons/tray@2x.png")
    } else {
        include_bytes!("../icons/tray.png")
    }
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref();
    let _ = match id {
        POINT => {
            Action::Point.open(app);
            Ok(())
        }
        OPEN => crate::dock::show_main(app, None),
        QUIT => {
            app.exit(0);
            Ok(())
        }
        _ => match id.strip_prefix(AGENT) {
            Some(agent_id) => crate::dock::show_main(app, Some(agent_id.to_string())),
            None => Ok(()),
        },
    };
}

/// Rebuilds the menu and the count from the current familiars and their state.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else { return };
    let Some(icon) = tray.icon.lock().ok().and_then(|i| i.clone()) else { return };
    let agents = tray.db.list_agents().unwrap_or_default();
    let rows: Vec<Row> = {
        let (Ok(seen), Ok(faces)) = (tray.seen.lock(), tray.faces.lock()) else { return };
        let row = |a: &Agent| {
            let status = seen.status(&a.id);
            Row { id: a.id.clone(), text: label(&a.name, status), face: faces.get(&a.id).map(|f| with_status(f, status)) }
        };
        agents.iter().map(row).collect()
    };
    let working = tray.seen.lock().map(|s| agents.iter().filter(|a| s.busy.contains(&a.id)).count()).unwrap_or(0);
    let _ = icon.set_title(title(working));
    let _ = icon.set_tooltip(Some(tooltip(working)));
    let point_key = (Action::Point.enabled(&tray.db) && app.state::<Quick>().point.error().is_none())
        .then(|| Action::Point.text(&tray.db));
    let _ = icon.with_inner_tray_icon(move |icon| match build_menu(rows, point_key) {
        Ok(menu) => icon.set_menu(Some(Box::new(menu))),
        Err(e) => eprintln!("Couldn't update the menu bar's menu: {e}"),
    });
}

struct Row {
    id: String,
    text: String,
    face: Option<Image<'static>>,
}

/// Only on the main thread. Its clicks reach `on_menu` like those of Tauri's own menus.
fn build_menu(rows: Vec<Row>, point_key: Option<String>) -> Result<muda::Menu, Box<dyn std::error::Error>> {
    let menu = muda::Menu::new();
    let key = point_key.and_then(|key| key.parse().ok());
    menu.append(&muda::MenuItem::with_id(POINT, "Point and Chat…", true, key))?;
    menu.append(&muda::PredefinedMenuItem::separator())?;
    if rows.is_empty() {
        menu.append(&muda::MenuItem::new("No familiars yet", false, None))?;
    }
    for Row { id, text, face } in rows {
        let face = face.map(|f| muda::Icon::from_rgba(f.rgba().to_vec(), f.width(), f.height())).transpose()?;
        menu.append(&muda::IconMenuItem::with_id(format!("{AGENT}{id}"), text, true, face, None))?;
    }
    menu.append(&muda::PredefinedMenuItem::separator())?;
    menu.append(&muda::MenuItem::with_id(OPEN, "Open Grimoire", true, None))?;
    menu.append(&muda::MenuItem::with_id(QUIT, "Quit Grimoire", true, Some("CmdOrCtrl+Q".parse()?)))?;
    show_pictures(&menu);
    Ok(menu)
}

/// macOS 27 hides the pictures in menus unless an item asks to keep its own.
fn show_pictures(menu: &muda::Menu) {
    use muda::ContextMenu;
    if !objc2::available!(macos = 27.0) {
        return;
    }
    /// NSMenuItemImageVisibilityVisible, which objc2-app-kit doesn't have yet.
    const VISIBLE: isize = 1;
    // SAFETY: `menu` keeps its NSMenu alive, and macOS 27 has this property on every NSMenuItem.
    unsafe {
        for item in (*menu.ns_menu().cast::<NSMenu>()).itemArray() {
            let _: () = msg_send![&*item, setPreferredImageVisibility: VISIBLE];
        }
    }
}

/// Called whenever a familiar starts or stops working.
pub fn agent_status(app: &AppHandle, agent_id: &str, busy: bool) {
    let Some(tray) = app.try_state::<Tray>() else { return };
    let in_front = !crate::notify::in_background(app);
    if let Ok(mut seen) = tray.seen.lock() {
        if busy {
            seen.busy.insert(agent_id.to_string());
        } else {
            seen.finished(agent_id, in_front);
        }
    }
    refresh(app);
}

/// The main window came to the front: the chat it shows has been seen.
pub fn main_focused(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else { return };
    let changed = tray.seen.lock().is_ok_and(|mut s| match s.open.clone() {
        Some(open) => s.unread.remove(&open),
        None => false,
    });
    if changed {
        refresh(app);
    }
}

#[tauri::command]
pub fn set_open_agent(app: AppHandle, tray: State<Tray>, agent_id: Option<String>) {
    let changed = tray.seen.lock().is_ok_and(|mut s| {
        s.open = agent_id.clone();
        agent_id.is_some_and(|id| s.unread.remove(&id))
    });
    if changed {
        refresh(&app);
    }
}

/// Takes the familiars' faces for the menu, as base64 PNGs by familiar id.
#[tauri::command]
pub fn set_menu_faces(app: AppHandle, tray: State<Tray>, faces: HashMap<String, String>) -> Result<(), String> {
    let decode = |(id, png): (String, String)| {
        let png = STANDARD.decode(png).map_err(|e| e.to_string())?;
        Ok((id, Image::from_bytes(&png).map_err(|e| e.to_string())?))
    };
    let faces = faces.into_iter().map(decode).collect::<Result<_, String>>()?;
    *tray.faces.lock().map_err(|_| "menu bar state poisoned")? = faces;
    refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn menu_bar_visible(tray: State<Tray>) -> bool {
    visible(&tray.db)
}

#[tauri::command]
pub fn set_menu_bar_visible(app: AppHandle, tray: State<Tray>, visible: bool) -> Result<bool, String> {
    tray.db.set_setting(KEY, if visible { "shown" } else { "hidden" })?;
    set_visible(&app, visible)?;
    Ok(visible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_count() {
        assert_eq!(label("Scribe", Status::Working), "Scribe · Working");
        assert_eq!(label("Scribe", Status::NewReply), "Scribe · New reply");
        assert_eq!(label("Scribe", Status::Idle), "Scribe");
        assert_eq!(title(0), None);
        assert_eq!(title(2).as_deref(), Some("2"));
        assert_eq!(tooltip(1), "Grimoire, 1 familiar working");
        assert_eq!(tooltip(3), "Grimoire, 3 familiars working");
    }

    #[test]
    fn a_dot_shows_only_when_something_is_going_on() {
        let face = Image::new_owned([200, 0, 0, 255].repeat(36 * 36), 36, 36);
        let pixel = |image: &Image, x: usize, y: usize| image.rgba()[(y * 36 + x) * 4..][..4].to_vec();
        assert_eq!(with_status(&face, Status::Idle).rgba(), face.rgba());
        let working = with_status(&face, Status::Working);
        assert_eq!(pixel(&working, 28, 28), [48, 209, 88, 255], "the dot");
        assert_eq!(pixel(&working, 28, 19)[3], 0, "the clear ring around it");
        assert_eq!(pixel(&working, 5, 5), [200, 0, 0, 255], "the rest of the face");
        assert_eq!(pixel(&with_status(&face, Status::NewReply), 28, 28), [10, 132, 255, 255]);
    }

    #[test]
    fn a_reply_is_new_unless_its_chat_is_open_in_front() {
        let mut seen = Seen { open: Some("a1".into()), ..Seen::default() };
        seen.busy.insert("a1".into());
        assert_eq!(seen.status("a1"), Status::Working);
        seen.finished("a1", true);
        assert_eq!(seen.status("a1"), Status::Idle);
        seen.finished("a1", false);
        assert_eq!(seen.status("a1"), Status::NewReply, "the window was in the background");
        seen.finished("a2", true);
        assert_eq!(seen.status("a2"), Status::NewReply, "another familiar's chat was open");
    }

    #[test]
    fn hidden_only_when_turned_off() {
        let db = Db::open_in_memory().unwrap();
        assert!(visible(&db));
        db.set_setting(KEY, "hidden").unwrap();
        assert!(!visible(&db));
    }
}
