//! Files a familiar made in its workspace, shown under its reply: images, audio, video, HTML
//! reports, Markdown and CSV. Only regular files inside the workspace, never hidden ones, and only
//! these types. Pages load in a frame with scripts off and no network.

use crate::AppState;
use serde::Serialize;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::os::unix::fs::OpenOptionsExt;
use tauri::http::{header, Response, StatusCode};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

/// Serves outputs at `output://localhost/<familiar id>/<path in its workspace>`, so a report's
/// relative links to its own images and styles resolve through the same checks.
pub const SCHEME: &str = "output";
/// Files read whole: pages, Markdown, CSV and images. Audio and video are read in ranges.
const MAX_WHOLE_BYTES: u64 = 20 * 1024 * 1024;
/// The largest piece of audio or video one request gets.
const MAX_RANGE_BYTES: u64 = 4 * 1024 * 1024;
/// Text a reply's viewer reads through `read_output_text`.
const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LISTED: usize = 12;
/// The windows that show chats. Any other webview gets nothing from this scheme.
const WINDOWS: &[&str] = &["main", crate::dock::LABEL, crate::quick::LABEL];
/// Pages get no scripts, no network and no forms; their own files load through this scheme.
const PAGE_POLICY: &str = "default-src 'none'; img-src output: data:; media-src output:; style-src output: 'unsafe-inline'; font-src output: data:; form-action 'none'; base-uri 'none'";

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Video,
    Audio,
    Page,
    Markdown,
    Table,
    /// A stylesheet a page links to. Served, never listed.
    Style,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    /// Inside the workspace, with `/` between folders.
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
}

fn kind_of(path: &Path) -> Option<(Kind, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => (Kind::Image, "image/png"),
        "jpg" | "jpeg" => (Kind::Image, "image/jpeg"),
        "gif" => (Kind::Image, "image/gif"),
        "webp" => (Kind::Image, "image/webp"),
        "svg" => (Kind::Image, "image/svg+xml"),
        "mp4" | "m4v" => (Kind::Video, "video/mp4"),
        "mov" => (Kind::Video, "video/quicktime"),
        "webm" => (Kind::Video, "video/webm"),
        "mp3" => (Kind::Audio, "audio/mpeg"),
        "m4a" => (Kind::Audio, "audio/mp4"),
        "wav" => (Kind::Audio, "audio/wav"),
        "ogg" | "oga" => (Kind::Audio, "audio/ogg"),
        "flac" => (Kind::Audio, "audio/flac"),
        "html" | "htm" => (Kind::Page, "text/html; charset=utf-8"),
        "md" | "markdown" => (Kind::Markdown, "text/markdown; charset=utf-8"),
        "csv" => (Kind::Table, "text/csv; charset=utf-8"),
        "tsv" => (Kind::Table, "text/tab-separated-values; charset=utf-8"),
        "css" => (Kind::Style, "text/css; charset=utf-8"),
        _ => return None,
    })
}

/// The file `requested` names, if it is a supported, visible, regular file inside `workspace`.
/// `requested` is relative to the workspace or absolute. Links are followed, then checked, so one
/// that points outside the workspace is refused.
pub fn resolve(workspace: &Path, requested: &str) -> Result<(PathBuf, String, Kind, &'static str), String> {
    let requested = requested.trim();
    let refused = || format!("{requested} isn't a file Grimoire can show from this workspace.");
    if requested.is_empty() || requested.contains('\0') {
        return Err(refused());
    }
    let root = workspace.canonicalize().map_err(|_| "This familiar's workspace folder is missing.".to_string())?;
    let joined = if Path::new(requested).is_absolute() { PathBuf::from(requested) } else { root.join(requested) };
    let file = joined.canonicalize().map_err(|_| format!("{requested} isn't in the workspace anymore."))?;
    let relative = file.strip_prefix(&root).map_err(|_| refused())?;
    let mut parts = Vec::new();
    for part in relative.components() {
        let Component::Normal(name) = part else { return Err(refused()) };
        let name = name.to_str().ok_or_else(refused)?;
        if name.starts_with('.') {
            return Err(refused());
        }
        parts.push(name);
    }
    let (kind, mime) = kind_of(&file).ok_or_else(refused)?;
    if parts.is_empty() || !file.metadata().map(|m| m.is_file()).unwrap_or(false) {
        return Err(refused());
    }
    let path = parts.join("/");
    Ok((file, path, kind, mime))
}

// Open the canonical path without following a replacement symlink, then size that same descriptor.
fn open_output(path: &Path) -> std::io::Result<(std::fs::File, u64)> {
    #[cfg(target_os = "macos")]
    let no_links = libc::O_NOFOLLOW_ANY;
    #[cfg(not(target_os = "macos"))]
    let no_links = libc::O_NOFOLLOW;
    let file = std::fs::File::options().read(true).custom_flags(no_links | libc::O_NONBLOCK).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok((file, metadata.len()))
}

/// The outputs among `paths` that exist, in order, without repeats or stylesheets.
pub fn inspect(workspace: &Path, paths: &[String]) -> Vec<Output> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for requested in paths.iter().take(MAX_LISTED * 4) {
        let Ok((file, path, kind, _)) = resolve(workspace, requested) else { continue };
        if kind == Kind::Style || !seen.insert(path.clone()) {
            continue;
        }
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        found.push(Output { path, name, kind, size });
        if found.len() == MAX_LISTED {
            break;
        }
    }
    found
}

/// The local folder of a familiar on this Mac. One on a linked Mac or over SSH has none here.
fn workspace(state: &AppState, agent_id: &str) -> Result<PathBuf, String> {
    crate::link::local_only(agent_id)?;
    let agent = state.db.get_agent(agent_id)?.ok_or("That familiar no longer exists.")?;
    if agent.provider.text_only() {
        return Err("This familiar only supports text.".into());
    }
    if agent.host.is_some() {
        return Err("This familiar's files are on another Mac.".into());
    }
    Ok(PathBuf::from(agent.workspace))
}

#[tauri::command]
pub fn list_outputs(state: State<AppState>, agent_id: String, paths: Vec<String>) -> Result<Vec<Output>, String> {
    Ok(inspect(&workspace(&state, &agent_id)?, &paths))
}

/// A Markdown or CSV output's text, for the viewer to render itself.
#[tauri::command]
pub fn read_output_text(state: State<AppState>, agent_id: String, path: String) -> Result<String, String> {
    let (file, name, kind, _) = resolve(&workspace(&state, &agent_id)?, &path)?;
    if !matches!(kind, Kind::Markdown | Kind::Table) {
        return Err(format!("{name} isn't a text file."));
    }
    let (file, size) = open_output(&file).map_err(|e| e.to_string())?;
    if size > MAX_TEXT_BYTES {
        return Err(format!("{name} is over 2 MB, too big to show here."));
    }
    let mut bytes = vec![0; size as usize];
    (&file).read_exact(&mut bytes).map_err(|e| format!("Could not read {name}: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[tauri::command]
pub fn reveal_output(app: AppHandle, state: State<AppState>, agent_id: String, path: String) -> Result<(), String> {
    let (file, ..) = resolve(&workspace(&state, &agent_id)?, &path)?;
    app.opener().reveal_item_in_dir(file).map_err(|e| e.to_string())
}

/// `bytes=a-b` or `bytes=a-` against a file of `size` bytes, capped at `MAX_RANGE_BYTES`.
/// None for a missing or unreadable header; Err for one past the end.
fn byte_range(header: Option<&str>, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = header?.trim().strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let (start, end) = match (start.trim().parse::<u64>().ok(), end.trim().parse::<u64>().ok()) {
        (Some(start), end) => (start, end.unwrap_or(u64::MAX)),
        // `bytes=-n` asks for the last n bytes.
        (None, Some(last)) if last > 0 => (size.saturating_sub(last), u64::MAX),
        _ => return None,
    };
    if start >= size || end < start {
        return Some(Err(()));
    }
    let end = end.min(size - 1).min(start + MAX_RANGE_BYTES - 1);
    Some(Ok((start, end)))
}

/// What the scheme answers for `uri_path`, `/<familiar id>/<path>`, given the familiar's workspace.
fn respond(lookup: impl Fn(&str) -> Option<PathBuf>, uri_path: &str, range: Option<&str>) -> Response<Vec<u8>> {
    let status = |code: StatusCode| Response::builder().status(code).body(Vec::new()).unwrap_or_default();
    let mut parts = uri_path.trim_start_matches('/').splitn(2, '/');
    let (Some(agent), Some(rest)) = (parts.next(), parts.next()) else { return status(StatusCode::NOT_FOUND) };
    let agent = crate::attachments::decode_name(agent);
    let rest = crate::attachments::decode_name(rest);
    let Some(root) = lookup(&agent) else { return status(StatusCode::NOT_FOUND) };
    // Absolute paths come only from the viewer's own requests, which send workspace paths.
    if Path::new(&rest).is_absolute() {
        return status(StatusCode::NOT_FOUND);
    }
    let Ok((file, _, kind, mime)) = resolve(&root, &rest) else { return status(StatusCode::NOT_FOUND) };
    let Ok((mut file, size)) = open_output(&file) else { return status(StatusCode::NOT_FOUND) };
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_SECURITY_POLICY, PAGE_POLICY)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes");
    let media = matches!(kind, Kind::Video | Kind::Audio);
    let (start, end, partial) = match byte_range(range, size) {
        Some(Ok((start, end))) => (start, end, true),
        Some(Err(())) => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Vec::new())
                .unwrap_or_default()
        }
        None if size == 0 => return builder.body(Vec::new()).unwrap_or_default(),
        None if media => (0, (size - 1).min(MAX_RANGE_BYTES - 1), size > MAX_RANGE_BYTES),
        None if size > MAX_WHOLE_BYTES => return status(StatusCode::PAYLOAD_TOO_LARGE),
        None => (0, size - 1, false),
    };
    let mut body = vec![0; (end - start + 1) as usize];
    if file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut body)).is_err() {
        return status(StatusCode::NOT_FOUND);
    }
    let builder = if partial {
        builder.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
    } else {
        builder
    };
    builder.header(header::CONTENT_LENGTH, body.len()).body(body).unwrap_or_default()
}

pub fn protocol(ctx: tauri::UriSchemeContext<'_, tauri::Wry>, request: tauri::http::Request<Vec<u8>>, responder: tauri::UriSchemeResponder) {
    let allowed = WINDOWS.contains(&ctx.webview_label());
    let app = ctx.app_handle().clone();
    let path = request.uri().path().to_string();
    let range = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    tauri::async_runtime::spawn_blocking(move || {
        let lookup = |agent: &str| allowed.then(|| workspace(&app.state::<AppState>(), agent).ok()).flatten();
        responder.respond(respond(lookup, &path, range.as_deref()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grimoire-outputs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn workspace_with_files() -> (PathBuf, PathBuf) {
        let base = temp_dir();
        let ws = base.join("ws");
        std::fs::create_dir_all(ws.join("out/charts")).unwrap();
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        std::fs::write(ws.join("report.html"), "<h1>Hi</h1>").unwrap();
        std::fs::write(ws.join("out/charts/sales.png"), b"\x89PNG....").unwrap();
        std::fs::write(ws.join("out/data.csv"), "a,b\n1,2\n").unwrap();
        std::fs::write(ws.join("clip.mp4"), (0..100u8).collect::<Vec<_>>()).unwrap();
        std::fs::write(ws.join("notes.txt"), "x").unwrap();
        std::fs::write(ws.join("app.js"), "alert(1)").unwrap();
        std::fs::write(ws.join(".git/secret.png"), b"x").unwrap();
        std::fs::write(ws.join(".hidden.html"), "x").unwrap();
        std::fs::write(ws.join("style.css"), "h1{}").unwrap();
        std::fs::write(base.join("outside.png"), b"x").unwrap();
        (base, ws)
    }

    #[test]
    fn shows_only_supported_visible_files_inside_the_workspace() {
        let (base, ws) = workspace_with_files();
        let ok = |p: &str| resolve(&ws, p).map(|(_, rel, kind, _)| (rel, kind));
        assert_eq!(ok("report.html").unwrap(), ("report.html".into(), Kind::Page));
        assert_eq!(ok("./out/charts/sales.png").unwrap(), ("out/charts/sales.png".into(), Kind::Image));
        assert_eq!(ok(&ws.join("out/data.csv").to_string_lossy()).unwrap(), ("out/data.csv".into(), Kind::Table));
        assert_eq!(ok("out/../clip.mp4").unwrap(), ("clip.mp4".into(), Kind::Video));
        for refused in ["notes.txt", "app.js", ".git/secret.png", ".hidden.html", "../outside.png", "", "out", "missing.png", "a\0b.png"] {
            assert!(ok(refused).is_err(), "{refused:?} should be refused");
        }
        assert!(ok(&base.join("outside.png").to_string_lossy()).is_err());
        assert!(ok("/etc/hosts").is_err());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_that_lead_outside_the_workspace() {
        let (base, ws) = workspace_with_files();
        std::os::unix::fs::symlink(base.join("outside.png"), ws.join("escape.png")).unwrap();
        std::os::unix::fs::symlink(ws.join("report.html"), ws.join("alias.html")).unwrap();
        std::os::unix::fs::symlink(&base, ws.join("up")).unwrap();
        let (path, ..) = resolve(&ws, "out/charts/sales.png").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(base.join("outside.png"), &path).unwrap();
        assert!(open_output(&path).is_err());
        assert!(resolve(&ws, "escape.png").is_err());
        assert!(resolve(&ws, "up/outside.png").is_err());
        assert_eq!(resolve(&ws, "alias.html").unwrap().1, "report.html");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn lists_each_found_output_once() {
        let (base, ws) = workspace_with_files();
        let paths = ["report.html", "./report.html", "missing.png", "style.css", "out/data.csv", "notes.txt"].map(String::from);
        let found = inspect(&ws, &paths);
        let listed: Vec<_> = found.iter().map(|o| (o.name.as_str(), o.kind)).collect();
        assert_eq!(listed, [("report.html", Kind::Page), ("data.csv", Kind::Table)]);
        assert_eq!(found[0].size, 11);
        let many: Vec<String> = (0..40).map(|_| "report.html".to_string()).collect();
        assert_eq!(inspect(&ws, &many).len(), 1);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn reads_byte_ranges() {
        assert_eq!(byte_range(Some("bytes=0-9"), 100), Some(Ok((0, 9))));
        assert_eq!(byte_range(Some("bytes=90-"), 100), Some(Ok((90, 99))));
        assert_eq!(byte_range(Some("bytes=-10"), 100), Some(Ok((90, 99))));
        assert_eq!(byte_range(Some("bytes=0-500"), 100), Some(Ok((0, 99))));
        assert_eq!(byte_range(Some("bytes=100-"), 100), Some(Err(())));
        assert_eq!(byte_range(Some("bytes=5-2"), 100), Some(Err(())));
        assert_eq!(byte_range(Some("bytes=0-"), u64::MAX), Some(Ok((0, MAX_RANGE_BYTES - 1))));
        assert_eq!(byte_range(Some("items=0-1"), 100), None);
        assert_eq!(byte_range(None, 100), None);
    }

    #[test]
    fn serves_outputs_with_a_locked_down_policy() {
        let (base, ws) = workspace_with_files();
        let lookup = |agent: &str| (agent == "a b").then(|| ws.clone());
        let page = respond(lookup, "/a%20b/report.html", None);
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.body(), b"<h1>Hi</h1>");
        assert_eq!(page.headers()[header::CONTENT_SECURITY_POLICY], PAGE_POLICY);
        assert!(PAGE_POLICY.starts_with("default-src 'none'") && !PAGE_POLICY.contains("script"));
        assert_eq!(page.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

        let image = respond(lookup, "/a%20b/out/charts/sales.png", None);
        assert_eq!(image.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(respond(lookup, "/a%20b/style.css", None).status(), StatusCode::OK);

        let part = respond(lookup, "/a%20b/clip.mp4", Some("bytes=10-19"));
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(part.body(), &(10..20u8).collect::<Vec<_>>());
        assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 10-19/100");
        assert_eq!(respond(lookup, "/a%20b/clip.mp4", Some("bytes=200-")).status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(respond(lookup, "/a%20b/clip.mp4", None).body().len(), 100);

        for missing in ["/a%20b/app.js", "/a%20b/..%2F..%2Foutside.png", "/a%20b/.git/secret.png", "/other/report.html", "/a%20b", "/", "/a%20b/%2Fetc%2Fhosts"] {
            assert_eq!(respond(lookup, missing, None).status(), StatusCode::NOT_FOUND, "{missing}");
        }
        std::fs::remove_dir_all(base).unwrap();
    }
}
