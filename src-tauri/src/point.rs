//! A one-shot user selection, independent of the familiar's computer control tools.
use crate::computer::{self, Permissions};
use crate::dock::Area;
use crate::AppState;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
use objc2_foundation::NSData;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "point";

extern "C" {
    fn grimoire_point_show(view: *mut objc2_app_kit::NSView);
    fn grimoire_point_target(picker: u32, x: f64, y: f64) -> *mut NSData;
    fn grimoire_point_image(picker: u32, x: f64, y: f64, width: f64, height: f64) -> *mut NSData;
}

pub fn toggle(app: &AppHandle) -> Result<(), String> {
    if let Some(picker) = app.get_webview_window(LABEL) {
        return picker.destroy().map_err(|e| e.to_string());
    }
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Point and Chat")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .accept_first_mouse(true)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    window.with_webview(|view| {
        // SAFETY: Tauri lends us a live WKWebView on the AppKit main thread.
        unsafe { grimoire_point_show(view.inner().cast()) };
    }).map_err(|e| e.to_string())
}

fn check(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != LABEL {
        return Err("Point and Chat is closed.".into());
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Picker {
    permissions: Permissions,
    images: bool,
    x: f64,
    y: f64,
}

struct Frame {
    number: u32,
    focused: bool,
    area: Area,
    pointer: (f64, f64),
}

/// Use AppKit points throughout, including when two displays have different pixel densities.
async fn frame(window: &WebviewWindow) -> Result<Frame, String> {
    check(window)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.with_webview(move |view| {
        let Some(primary) = MainThreadMarker::new().and_then(|m| NSScreen::screens(m).firstObject()) else { return };
        // SAFETY: with_webview provides a live AppKit window on the main thread.
        let picker = unsafe { &*view.ns_window().cast::<NSWindow>() };
        // The web view lives in the panel. The Tauri window itself stays hidden.
        if !picker.isVisible() {
            return;
        }
        let f = picker.frame();
        let top = f.origin.y + f.size.height;
        let p = NSEvent::mouseLocation();
        let _ = tx.send(Frame {
            number: picker.windowNumber() as u32,
            focused: picker.isKeyWindow(),
            area: Area { x: f.origin.x, y: primary.frame().size.height - top, width: f.size.width, height: f.size.height },
            pointer: (p.x - f.origin.x, top - p.y),
        });
    }).map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "Couldn't locate the display.".into())
}

#[tauri::command]
pub async fn point_info(window: WebviewWindow, app: AppHandle, state: State<'_, AppState>) -> Result<Picker, String> {
    let (x, y) = frame(&window).await?.pointer;
    let permissions = computer::system(&app, state.approvals.clone()).permissions();
    Ok(Picker { permissions, images: objc2::available!(macos = 14.0), x, y })
}

#[derive(Default, Deserialize, Serialize)]
pub struct Target {
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    width: f64,
    #[serde(default)]
    height: f64,
    app: String,
    icon: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    secure: bool,
}

fn inside(area: Area, x: f64, y: f64, width: f64, height: f64) -> bool {
    x >= 0.0 && y >= 0.0 && width >= 1.0 && height >= 1.0 && x + width <= area.width && y + height <= area.height
}

#[tauri::command]
pub async fn point_target(window: WebviewWindow, x: f64, y: f64) -> Result<Option<Target>, String> {
    let Frame { number, area, focused, .. } = frame(&window).await?;
    if !focused || !inside(area, x.floor(), y.floor(), 1.0, 1.0) {
        return Ok(None);
    }
    tokio::task::spawn_blocking(move || {
        // SAFETY: point.m takes values and returns a retained NSData or null. No AppKit window crosses threads.
        let data = unsafe { Retained::from_raw(grimoire_point_target(number, area.x + x, area.y + y)) }?;
        let mut target: Target = serde_json::from_slice(&data.to_vec()).ok()?;
        target.x -= area.x;
        target.y -= area.y;
        if !inside(area, target.x, target.y, target.width, target.height) {
            // Do not share the text of an element extending past the selected display.
            target.text.clear();
        }
        Some(target)
    }).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn point_capture(window: WebviewWindow, app: AppHandle, state: State<'_, AppState>, x: f64, y: f64, width: f64, height: f64) -> Result<tauri::ipc::Response, String> {
    let Frame { number, area, focused, .. } = frame(&window).await?;
    if !inside(area, x, y, width, height) || !focused {
        return Err("Pick an area on this display.".into());
    }
    if !computer::system(&app, state.approvals.clone()).permissions().screen_recording {
        return Err("Allow Screen Recording to share images.".into());
    }
    if !objc2::available!(macos = 14.0) {
        return Err("Picking images needs macOS 14 or later.".into());
    }
    tokio::task::spawn_blocking(move || {
        // SAFETY: as above. The native call excludes the picker's own window.
        let data = unsafe { Retained::from_raw(grimoire_point_image(number, area.x + x, area.y + y, width, height)) }
            .ok_or("Couldn't capture the selection. Check Screen Recording access and try again.")?;
        if data.len() as u64 > crate::attachments::MAX_FILE_BYTES {
            return Err("That image is over 20 MB. Pick a smaller area.".into());
        }
        Ok(tauri::ipc::Response::new(data.to_vec()))
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn point_finish(window: WebviewWindow, app: AppHandle, state: State<'_, AppState>, agent_id: String, x: f64, y: f64) -> Result<(), String> {
    let area = frame(&window).await?.area;
    crate::quick::set_quick_agent(state, agent_id.clone())?;
    crate::quick::show_selection(&app, area, x, y, &agent_id)?;
    window.destroy().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn point_cancel(window: WebviewWindow) -> Result<(), String> {
    check(&window)?;
    window.destroy().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_capture_inside_the_picker_on_a_second_display() {
        let area = Area { x: -1280.0, y: 25.0, width: 1280.0, height: 695.0 };
        assert!(inside(area, 1200.0, 600.0, 80.0, 95.0));
        assert!(!inside(area, -1.0, 0.0, 10.0, 10.0));
        assert!(!inside(area, 0.0, 0.0, 1281.0, 10.0));
        assert!(!inside(area, 0.0, 0.0, 10.0, f64::NAN));
        assert!(!inside(area, 0.0, 0.0, 0.0, 1.0));
    }
}
