//! Projects: named groups of this Mac's familiars that share files. The person picks the members.
//! A member can publish a file from its workspace to the project, copy a project file into its own
//! workspace, or send a file to one other member, who sees it as incoming and accepts or declines it.
//!
//! Grimoire keeps the bytes under `projects/<project id>/` in the app data folder, named by id, so a
//! file name never becomes a path there. Reads and writes stay inside the familiar's own workspace:
//! no symlinks, no `..`, no overwrite unless asked. Every call checks membership again, so removing a
//! familiar from a project, or deleting it, ends what it could do there and expires its waiting files.

use crate::db::{now_ms, Agent, Db};
use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

pub const TOOL_NAMES: [&str; 6] =
    ["list_projects", "publish_project_file", "get_project_file", "send_project_file", "accept_project_file", "decline_project_file"];
/// Tells windows to reload the projects page.
pub const CHANGED: &str = "projects_changed";
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Shared files plus waiting transfers, per project.
const MAX_PROJECT_BYTES: u64 = 250 * 1024 * 1024;
const MAX_FILES: i64 = 200;
/// Waiting files one familiar can have coming in, so another can't flood it.
const MAX_WAITING: i64 = 20;
const MAX_MEMBERS: usize = 24;
const MAX_NAME_CHARS: usize = 80;
const MAX_NOTE_CHARS: usize = 500;
const MAX_PATH_CHARS: usize = 400;
const MAX_DEPTH: usize = 8;
/// A file nobody accepts in a week expires.
const WAITING_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Finished transfers each project keeps for its history.
const KEEP_CLOSED: i64 = 30;
const SOURCE: &str = "Project file";

/// Mutating file work runs one at a time, so two accepts or publishes can't race for the same name.
static WRITE: Mutex<()> = Mutex::new(());

pub fn init(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS projects (
               id TEXT PRIMARY KEY,
               name TEXT NOT NULL COLLATE NOCASE UNIQUE,
               created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS project_members (
               project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
               agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
               added_at INTEGER NOT NULL,
               PRIMARY KEY (project_id, agent_id)
             );
             CREATE INDEX IF NOT EXISTS project_members_by_agent ON project_members(agent_id);
             CREATE TABLE IF NOT EXISTS project_files (
               id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
               name TEXT NOT NULL COLLATE NOCASE,
               size INTEGER NOT NULL,
               published_by TEXT,
               published_at INTEGER NOT NULL,
               UNIQUE (project_id, name)
             );
             CREATE TABLE IF NOT EXISTS project_transfers (
               id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
               from_id TEXT NOT NULL,
               to_id TEXT NOT NULL,
               name TEXT NOT NULL,
               size INTEGER NOT NULL,
               note TEXT,
               status TEXT NOT NULL DEFAULT 'waiting',
               saved_as TEXT,
               created_at INTEGER NOT NULL,
               closed_at INTEGER
             );
             CREATE INDEX IF NOT EXISTS project_transfers_by_recipient ON project_transfers(to_id, status);
             COMMIT;",
        )
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub members: Vec<String>,
    pub files: Vec<SharedFile>,
    /// Waiting ones first, then the latest finished ones.
    pub transfers: Vec<Transfer>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SharedFile {
    pub id: String,
    pub name: String,
    pub size: i64,
    /// The familiar that published it. It stays after that familiar leaves.
    pub published_by: Option<String>,
    pub published_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub project_id: String,
    pub from_id: String,
    pub to_id: String,
    pub name: String,
    pub size: i64,
    pub note: Option<String>,
    /// waiting, accepted, declined, or expired.
    pub status: String,
    /// Where it went in the recipient's workspace, relative to it.
    pub saved_as: Option<String>,
    pub created_at: i64,
    pub closed_at: Option<i64>,
}

/// A message to put in a familiar's main chat, for its next turn.
#[derive(Debug, PartialEq)]
pub struct Notice {
    pub agent_id: String,
    pub text: String,
}

fn row_to_transfer(r: &rusqlite::Row) -> rusqlite::Result<Transfer> {
    Ok(Transfer {
        id: r.get(0)?,
        project_id: r.get(1)?,
        from_id: r.get(2)?,
        to_id: r.get(3)?,
        name: r.get(4)?,
        size: r.get(5)?,
        note: r.get(6)?,
        status: r.get(7)?,
        saved_as: r.get(8)?,
        created_at: r.get(9)?,
        closed_at: r.get(10)?,
    })
}

const TRANSFER_COLUMNS: &str = "id, project_id, from_id, to_id, name, size, note, status, saved_as, created_at, closed_at";

fn load_project(c: &Connection, id: &str) -> rusqlite::Result<Option<Project>> {
    let Some((name, created_at)) =
        c.query_row("SELECT name, created_at FROM projects WHERE id = ?1", [id], |r| Ok((r.get::<_, String>(0)?, r.get(1)?))).optional()?
    else {
        return Ok(None);
    };
    let members = c
        .prepare_cached("SELECT m.agent_id FROM project_members m JOIN agents a ON a.id = m.agent_id WHERE m.project_id = ?1 ORDER BY a.created_at")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let files = c
        .prepare_cached("SELECT id, name, size, published_by, published_at FROM project_files WHERE project_id = ?1 ORDER BY name")?
        .query_map([id], |r| Ok(SharedFile { id: r.get(0)?, name: r.get(1)?, size: r.get(2)?, published_by: r.get(3)?, published_at: r.get(4)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let transfers = c
        .prepare_cached(&format!(
            "SELECT {TRANSFER_COLUMNS} FROM project_transfers WHERE project_id = ?1
             ORDER BY status = 'waiting' DESC, COALESCE(closed_at, created_at) DESC"
        ))?
        .query_map([id], row_to_transfer)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(Project { id: id.into(), name, created_at, members, files, transfers }))
}

pub fn list(db: &Db) -> Result<Vec<Project>, String> {
    db.with(|c| {
        let ids =
            c.prepare_cached("SELECT id FROM projects ORDER BY created_at")?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().filter_map(|id| load_project(c, id).transpose()).collect::<rusqlite::Result<Vec<_>>>()
    })
}

fn get(db: &Db, id: &str) -> Result<Project, String> {
    db.with(|c| load_project(c, id))?.ok_or_else(|| "That project no longer exists.".into())
}

fn get_transfer(db: &Db, id: &str) -> Result<Transfer, String> {
    db.with(|c| c.query_row(&format!("SELECT {TRANSFER_COLUMNS} FROM project_transfers WHERE id = ?1"), [id], row_to_transfer).optional())?
        .ok_or_else(|| "That file transfer no longer exists.".into())
}

// Bytes on disk.

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("projects")
}

fn app_root(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map(|dir| root(&dir)).map_err(|e| e.to_string())
}

fn blob(root: &Path, project: &str, id: &str) -> PathBuf {
    root.join(project).join(id)
}

fn store(root: &Path, project: &str, id: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = root.join(project);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("Couldn't make the project folder: {e}"))?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join(id))
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .map_err(|e| {
            let _ = std::fs::remove_file(dir.join(id));
            format!("Couldn't save the file for the project: {e}")
        })
}

fn load(root: &Path, project: &str, id: &str) -> Result<Vec<u8>, String> {
    read_capped(&blob(root, project, id)).map_err(|e| format!("Grimoire lost the stored copy of this file: {e}"))
}

fn discard(root: &Path, project: &str, id: &str) {
    let _ = std::fs::remove_file(blob(root, project, id));
}

/// Reads at most one byte past the cap, without following a link swapped in since the check, and
/// without hanging on a pipe.
fn read_capped(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    read_file(file)
}

fn read_file(file: File) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

// Familiars' workspaces.

/// A member's workspace on this Mac, resolved. Familiars on other Macs have none here.
fn workspace(agent: &Agent) -> Result<PathBuf, String> {
    if agent.host.is_some() {
        return Err(format!("{} runs on another Mac, so it can't share project files.", agent.name));
    }
    let path = Path::new(&agent.workspace);
    if !path.is_absolute() {
        return Err(format!("{}'s workspace isn't a full path.", agent.name));
    }
    let real = path.canonicalize().map_err(|_| format!("{}'s workspace folder is missing.", agent.name))?;
    if !real.is_dir() {
        return Err(format!("{}'s workspace isn't a folder.", agent.name));
    }
    Ok(real)
}

fn too_big(size: u64) -> String {
    format!("That file is {}. Project files can be at most {}.", format_size(size), format_size(MAX_FILE_BYTES))
}

// Resolve one component at a time relative to an open folder. A folder swapped for a
// symlink after validation must never redirect a subsequent read, write or rename.
fn open_child(dir: &File, part: &CString, flags: i32) -> std::io::Result<File> {
    // SAFETY: dir and the NUL-terminated single component live through openat. A successful
    // call returns a new owned descriptor. macOS promotes mode_t to int for varargs.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), part.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_int) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn parent_folder(ws: &Path, parts: &[String], create: bool) -> Result<(File, CString), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let (file, folders) = parts.split_last().ok_or("Give a file name.")?;
    #[cfg(target_os = "macos")]
    let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY;
    #[cfg(not(target_os = "macos"))]
    let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW;
    let mut dir = File::options().read(true).custom_flags(flags).open(ws).map_err(|e| format!("Couldn't open the workspace: {e}"))?;
    for part in folders {
        let component = CString::new(part.as_str()).map_err(|_| "Invalid folder name.")?;
        let open = || open_child(&dir, &component, libc::O_RDONLY | libc::O_DIRECTORY);
        let mut next = open();
        if create && next.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            // SAFETY: the directory descriptor and the single component are valid for this call.
            if unsafe { libc::mkdirat(dir.as_raw_fd(), component.as_ptr(), 0o700) } < 0 {
                return Err(format!("Couldn't create {part}: {}", std::io::Error::last_os_error()));
            }
            next = open();
        }
        dir = next.map_err(|e| format!("Couldn't open folder {part}. Check for a symlink or missing folder: {e}"))?;
    }
    Ok((dir, CString::new(file.as_str()).map_err(|_| "Invalid file name.")?))
}

/// Reads a regular file inside `ws`. `wanted` is relative to it, or a full path inside it.
/// Returns the file's own name and its bytes.
fn read_source(ws: &Path, wanted: &str) -> Result<(String, Vec<u8>), String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err("Give the file's path in your workspace.".into());
    }
    let path = ws.join(wanted);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| format!("There's no file at {wanted} in your workspace."))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{wanted} is a symlink. Projects share regular files only."));
    }
    if !meta.is_file() {
        return Err(format!("{wanted} isn't a regular file."));
    }
    // Following the folders in the path must still land inside the workspace.
    let real = path.canonicalize().map_err(|_| format!("There's no file at {wanted} in your workspace."))?;
    if !real.starts_with(ws) {
        return Err(format!("{wanted} is outside your workspace. Projects share files from your workspace only."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(too_big(meta.len()));
    }
    let relative = path.strip_prefix(ws).map_err(|_| "That file is outside your workspace.")?;
    let (dir, name) = parent_folder(ws, &relative_parts(&relative.to_string_lossy())?, false)?;
    let bytes = open_child(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK).and_then(read_file).map_err(|e| format!("Couldn't read {wanted}: {e}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(too_big(bytes.len() as u64));
    }
    let name = crate::attachments::clean_name(&real.file_name().unwrap_or_default().to_string_lossy());
    Ok((name, bytes))
}

/// The parts of a relative path to write to: plain names only, no `..`, no full paths.
fn relative_parts(wanted: &str) -> Result<Vec<String>, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() || wanted.chars().count() > MAX_PATH_CHARS {
        return Err("Give a path inside the workspace, like notes/report.md.".into());
    }
    let mut parts = Vec::new();
    for part in Path::new(wanted).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.chars().any(char::is_control) {
                    return Err("That path has control characters in it.".into());
                }
                parts.push(name.into_owned());
            }
            _ => return Err(format!("Give a path inside the workspace, without .. or a leading /, not {wanted}.")),
        }
    }
    if parts.is_empty() || parts.len() > MAX_DEPTH {
        return Err(format!("Give a path inside the workspace, at most {MAX_DEPTH} folders deep."));
    }
    Ok(parts)
}

/// Writes `bytes` to `wanted` inside `ws` through a temporary file and a rename. It makes missing
/// folders, refuses symlinks and folders on the way, and replaces a file only when `replace` is set.
/// Returns the path it wrote, relative to `ws`.
fn write_into(ws: &Path, wanted: &str, bytes: &[u8], replace: bool) -> Result<String, String> {
    use std::io::Write;
    let parts = relative_parts(wanted)?;
    let shown = parts.join("/");
    let (dir, file) = parent_folder(ws, &parts, true)?;
    let fd = dir.as_raw_fd();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstatat writes the full stat on success and does not follow the last component.
    if unsafe { libc::fstatat(fd, file.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        match unsafe { stat.assume_init() }.st_mode & libc::S_IFMT {
            libc::S_IFLNK => return Err(format!("{shown} is a symlink, so Grimoire won't replace it.")),
            libc::S_IFREG if replace => {}
            libc::S_IFREG => return Err(format!("{shown} already exists. Pick another path, or pass replace: true to overwrite it.")),
            _ => return Err(format!("{shown} isn't a regular file.")),
        }
    } else if std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotFound {
        return Err(format!("Couldn't check {shown}: {}", std::io::Error::last_os_error()));
    }
    let temp = CString::new(format!(".grimoire-{}.tmp", uuid::Uuid::new_v4().simple())).unwrap();
    let mut output =
        open_child(&dir, &temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL).map_err(|e| format!("Couldn't create a temporary file for {shown}: {e}"))?;
    let written = output.write_all(bytes).and_then(|()| output.sync_all()).and_then(|()| {
        // SAFETY: both names are single components in the open directory. linkat fails
        // atomically if someone created the destination after the existence check.
        let result = unsafe {
            if replace {
                libc::renameat(fd, temp.as_ptr(), fd, file.as_ptr())
            } else {
                libc::linkat(fd, temp.as_ptr(), fd, file.as_ptr(), 0)
            }
        };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    });
    if !replace || written.is_err() {
        // SAFETY: this names only our temporary entry in the still-open directory.
        unsafe { libc::unlinkat(fd, temp.as_ptr(), 0) };
    }
    written.map_err(|e| format!("Couldn't write {shown}: {e}"))?;
    Ok(shown)
}

// Membership and housekeeping.

fn clean_project_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(format!("Give the project a name of 1 to {MAX_NAME_CHARS} characters."));
    }
    Ok(name.to_string())
}

/// Checks the person's picks: familiars on this Mac that use tools, each once.
fn checked_members(db: &Db, members: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for id in members {
        if out.contains(id) {
            continue;
        }
        let agent = db.get_agent(id)?.ok_or("One of the familiars picked no longer exists.")?;
        if agent.host.is_some() {
            return Err(format!("{} runs on another Mac. Projects hold this Mac's familiars only.", agent.name));
        }
        if agent.provider.text_only() {
            return Err(format!("{} chats without tools or files, so it can't join a project.", agent.name));
        }
        out.push(agent.id);
    }
    if out.is_empty() || out.len() > MAX_MEMBERS {
        return Err(format!("Pick 1 to {MAX_MEMBERS} familiars."));
    }
    Ok(out)
}

/// Expires waiting files whose sender or recipient left the project, or that waited too long, and
/// trims old history. Deletes their stored bytes. Returns whether anything changed.
fn sweep(db: &Db, root: &Path) -> Result<bool, String> {
    let now = now_ms();
    let expired: Vec<(String, String)> = db.with(|c| {
        let rows = c
            .prepare_cached(
                "SELECT id, project_id FROM project_transfers t WHERE status = 'waiting' AND (
                   created_at < ?1
                   OR NOT EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = t.project_id AND m.agent_id = t.from_id)
                   OR NOT EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = t.project_id AND m.agent_id = t.to_id))",
            )?
            .query_map([now - WAITING_MS], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, _) in &rows {
            c.execute("UPDATE project_transfers SET status = 'expired', closed_at = ?2 WHERE id = ?1", params![id, now])?;
        }
        c.execute(
            "DELETE FROM project_transfers WHERE status != 'waiting' AND id NOT IN (
               SELECT id FROM project_transfers k WHERE k.project_id = project_transfers.project_id AND k.status != 'waiting'
               ORDER BY closed_at DESC LIMIT ?1)",
            [KEEP_CLOSED],
        )?;
        Ok(rows)
    })?;
    for (id, project) in &expired {
        discard(root, project, id);
    }
    Ok(!expired.is_empty())
}

fn locked_sweep(db: &Db, root: &Path) -> Result<bool, String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    sweep(db, root)
}

fn bytes_used(c: &Connection, project: &str) -> rusqlite::Result<u64> {
    c.query_row(
        "SELECT (SELECT COALESCE(SUM(size), 0) FROM project_files WHERE project_id = ?1)
              + (SELECT COALESCE(SUM(size), 0) FROM project_transfers WHERE project_id = ?1 AND status = 'waiting')",
        [project],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n.max(0) as u64)
}

fn over_quota(used: u64, adding: u64) -> Result<(), String> {
    if used + adding > MAX_PROJECT_BYTES {
        return Err(format!(
            "The project holds {} and can hold at most {}. Ask the person to remove some files first.",
            format_size(used),
            format_size(MAX_PROJECT_BYTES)
        ));
    }
    Ok(())
}

pub fn format_size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} bytes"),
        b if b < 1024 * 1024 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

// What the person does from the Projects page.

pub fn create(db: &Db, name: &str, members: &[String]) -> Result<Project, String> {
    let name = clean_project_name(name)?;
    let members = checked_members(db, members)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    db.with(|c| {
        if c.query_row("SELECT 1 FROM projects WHERE name = ?1", [&name], |_| Ok(())).optional()?.is_some() {
            return Ok(Err(format!("A project called \"{name}\" already exists.")));
        }
        let tx = c.unchecked_transaction()?;
        tx.execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)", params![id, name, now])?;
        for member in &members {
            tx.execute("INSERT INTO project_members (project_id, agent_id, added_at) VALUES (?1, ?2, ?3)", params![id, member, now])?;
        }
        tx.commit()?;
        Ok(Ok(()))
    })??;
    get(db, &id)
}

/// Renames a project and sets its members. Files waiting for or from a removed member expire.
pub fn update(db: &Db, root: &Path, id: &str, name: &str, members: &[String]) -> Result<Project, String> {
    let name = clean_project_name(name)?;
    let members = checked_members(db, members)?;
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    db.with(|c| {
        if c.query_row("SELECT 1 FROM projects WHERE id = ?1", [id], |_| Ok(())).optional()?.is_none() {
            return Ok(Err("That project no longer exists.".to_string()));
        }
        if c.query_row("SELECT 1 FROM projects WHERE name = ?1 AND id != ?2", [&name, id], |_| Ok(())).optional()?.is_some() {
            return Ok(Err(format!("A project called \"{name}\" already exists.")));
        }
        let tx = c.unchecked_transaction()?;
        tx.execute("UPDATE projects SET name = ?2 WHERE id = ?1", params![id, name])?;
        let kept = serde_json::to_string(&members).unwrap_or_default();
        tx.execute("DELETE FROM project_members WHERE project_id = ?1 AND agent_id NOT IN (SELECT value FROM json_each(?2))", params![id, kept])?;
        for member in &members {
            tx.execute("INSERT OR IGNORE INTO project_members (project_id, agent_id, added_at) VALUES (?1, ?2, ?3)", params![id, member, now])?;
        }
        tx.commit()?;
        Ok(Ok(()))
    })??;
    sweep(db, root)?;
    get(db, id)
}

pub fn delete(db: &Db, root: &Path, id: &str) -> Result<(), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let gone = db.with(|c| c.execute("DELETE FROM projects WHERE id = ?1", [id]))?;
    if gone == 0 {
        return Err("That project no longer exists.".into());
    }
    // The id is a UUID Grimoire made, so this stays inside the projects folder.
    if uuid::Uuid::parse_str(id).is_ok() {
        let _ = std::fs::remove_dir_all(root.join(id));
    }
    Ok(())
}

pub fn remove_file(db: &Db, root: &Path, project_id: &str, file_id: &str) -> Result<(), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let gone = db.with(|c| c.execute("DELETE FROM project_files WHERE id = ?1 AND project_id = ?2", [file_id, project_id]))?;
    if gone == 0 {
        return Err("That file is no longer in the project.".into());
    }
    discard(root, project_id, file_id);
    Ok(())
}

// What members do, from tools or, for accepting and declining, the person on their behalf.

/// The project `wanted` names, by id or name, if `caller` is a member.
fn member_project(db: &Db, caller: &str, wanted: &str) -> Result<Project, String> {
    let wanted = wanted.trim();
    let id: Option<String> = db.with(|c| {
        c.query_row(
            "SELECT p.id FROM projects p JOIN project_members m ON m.project_id = p.id AND m.agent_id = ?1
             WHERE p.id = ?2 OR p.name = ?2 ORDER BY p.id = ?2 DESC LIMIT 1",
            [caller, wanted],
            |r| r.get(0),
        )
        .optional()
    })?;
    let id = id.ok_or_else(|| format!("You aren't in a project called \"{wanted}\". Use list_projects to see yours."))?;
    get(db, &id)
}

fn agent(db: &Db, id: &str) -> Result<Agent, String> {
    db.get_agent(id)?.ok_or_else(|| "That familiar no longer exists.".into())
}

fn name_of(db: &Db, id: &str) -> String {
    db.get_agent(id).ok().flatten().map_or_else(|| "a familiar that was deleted".into(), |a| a.name)
}

pub fn publish(db: &Db, root: &Path, caller: &str, project: &str, path: &str, as_name: Option<&str>, replace: bool) -> Result<SharedFile, String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    sweep(db, root)?;
    let project = member_project(db, caller, project)?;
    let ws = workspace(&agent(db, caller)?)?;
    let (own_name, bytes) = read_source(&ws, path)?;
    let name = crate::attachments::clean_name(as_name.filter(|n| !n.trim().is_empty()).unwrap_or(&own_name));
    let size = bytes.len() as u64;
    let id = uuid::Uuid::new_v4().to_string();
    let old: Option<(String, i64)> = db.with(|c| {
        let old = c
            .query_row("SELECT id, size FROM project_files WHERE project_id = ?1 AND name = ?2", [&project.id, &name], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(old)
    })?;
    if old.is_some() && !replace {
        return Err(format!("The project already has a file called {name}. Pass replace: true to publish over it, or pick another name."));
    }
    if old.is_none() && project.files.len() as i64 >= MAX_FILES {
        return Err(format!("The project already holds {MAX_FILES} files. Ask the person to remove some first."));
    }
    let used = db.with(|c| bytes_used(c, &project.id))?;
    over_quota(used.saturating_sub(old.as_ref().map_or(0, |(_, s)| *s as u64)), size)?;
    store(root, &project.id, &id, &bytes)?;
    let now = now_ms();
    let saved = db.with(|c| {
        let tx = c.unchecked_transaction()?;
        if let Some((old_id, _)) = &old {
            tx.execute("DELETE FROM project_files WHERE id = ?1", [old_id])?;
        }
        tx.execute(
            "INSERT INTO project_files (id, project_id, name, size, published_by, published_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, project.id, name, size as i64, caller, now],
        )?;
        tx.commit()
    });
    if let Err(e) = saved {
        discard(root, &project.id, &id);
        return Err(e);
    }
    if let Some((old_id, _)) = old {
        discard(root, &project.id, &old_id);
    }
    Ok(SharedFile { id, name, size: size as i64, published_by: Some(caller.into()), published_at: now })
}

/// Copies a project file into the caller's workspace. Returns where, relative to the workspace.
pub fn fetch(db: &Db, root: &Path, caller: &str, project: &str, name: &str, save_as: Option<&str>, replace: bool) -> Result<String, String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let project = member_project(db, caller, project)?;
    let file = project
        .files
        .iter()
        .find(|f| f.id == name.trim() || f.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("The project {} has no file called {}. Use list_projects to see its files.", project.name, name.trim()))?;
    let ws = workspace(&agent(db, caller)?)?;
    let bytes = load(root, &project.id, &file.id)?;
    write_into(&ws, save_as.filter(|s| !s.trim().is_empty()).unwrap_or(&file.name), &bytes, replace)
}

pub fn send(db: &Db, root: &Path, caller: &str, project: &str, to: &str, path: &str, note: Option<&str>) -> Result<(Transfer, Notice), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    sweep(db, root)?;
    let project = member_project(db, caller, project)?;
    let members: Vec<Agent> = project.members.iter().filter_map(|id| db.get_agent(id).ok().flatten()).collect();
    let recipient =
        crate::tools::resolve_agent(&members, to).map_err(|_| format!("{} isn't a member of {}. Send files to members only.", to.trim(), project.name))?;
    if recipient.id == caller {
        return Err("You can't send a file to yourself. Use publish_project_file to share it with the project.".into());
    }
    let note = note.map(str::trim).filter(|n| !n.is_empty()).map(String::from);
    if note.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS) {
        return Err(format!("Keep the note under {MAX_NOTE_CHARS} characters."));
    }
    let waiting: i64 =
        db.with(|c| c.query_row("SELECT COUNT(*) FROM project_transfers WHERE to_id = ?1 AND status = 'waiting'", [&recipient.id], |r| r.get(0)))?;
    if waiting >= MAX_WAITING {
        return Err(format!("{} already has {MAX_WAITING} files waiting. Wait until it accepts or declines some.", recipient.name));
    }
    let ws = workspace(&agent(db, caller)?)?;
    let (name, bytes) = read_source(&ws, path)?;
    over_quota(db.with(|c| bytes_used(c, &project.id))?, bytes.len() as u64)?;
    let transfer = Transfer {
        id: uuid::Uuid::new_v4().to_string(),
        project_id: project.id.clone(),
        from_id: caller.into(),
        to_id: recipient.id.clone(),
        name,
        size: bytes.len() as i64,
        note,
        status: "waiting".into(),
        saved_as: None,
        created_at: now_ms(),
        closed_at: None,
    };
    store(root, &project.id, &transfer.id, &bytes)?;
    let t = &transfer;
    let saved = db.with(|c| {
        c.execute(
            "INSERT INTO project_transfers (id, project_id, from_id, to_id, name, size, note, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'waiting', ?8)",
            params![t.id, t.project_id, t.from_id, t.to_id, t.name, t.size, t.note, t.created_at],
        )
    });
    if let Err(e) = saved {
        discard(root, &project.id, &transfer.id);
        return Err(e);
    }
    // Keep user-controlled notes and file names out of the recipient's main chat.
    let text = format!("A project file is waiting for you. Use list_projects to review transfer {} before accepting or declining it.", transfer.id);
    Ok((transfer, Notice { agent_id: recipient.id.clone(), text }))
}

/// Who answers a transfer: its recipient through a tool, or the person on the Projects page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum By<'a> {
    Recipient(&'a str),
    Person,
}

/// Claims a waiting transfer for its recipient, after checking both ends are still members.
fn waiting_for(db: &Db, root: &Path, id: &str, by: By) -> Result<Transfer, String> {
    sweep(db, root)?;
    let transfer = get_transfer(db, id.trim())?;
    if let By::Recipient(caller) = by {
        if transfer.to_id != caller {
            return Err("That file wasn't sent to you.".into());
        }
    }
    match transfer.status.as_str() {
        "waiting" => Ok(transfer),
        "expired" => Err("That file expired: it waited a week, or its sender or recipient left the project.".into()),
        other => Err(format!("That file was already {other}.")),
    }
}

fn close(db: &Db, root: &Path, transfer: &Transfer, status: &str, saved_as: Option<&str>) -> Result<Transfer, String> {
    let now = now_ms();
    db.with(|c| {
        c.execute("UPDATE project_transfers SET status = ?2, saved_as = ?3, closed_at = ?4 WHERE id = ?1", params![transfer.id, status, saved_as, now])
    })?;
    discard(root, &transfer.project_id, &transfer.id);
    Ok(Transfer { status: status.into(), saved_as: saved_as.map(String::from), closed_at: Some(now), ..transfer.clone() })
}

/// Saves a waiting file into its recipient's workspace. Tells the sender, and the recipient when
/// the person accepted it for them.
pub fn accept(db: &Db, root: &Path, id: &str, by: By, save_as: Option<&str>, replace: bool) -> Result<(Transfer, Vec<Notice>), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let transfer = waiting_for(db, root, id, by)?;
    let recipient = agent(db, &transfer.to_id)?;
    let ws = workspace(&recipient)?;
    let bytes = load(root, &transfer.project_id, &transfer.id)?;
    let saved_as = write_into(&ws, save_as.filter(|s| !s.trim().is_empty()).unwrap_or(&transfer.name), &bytes, replace)?;
    let transfer = close(db, root, &transfer, "accepted", Some(&saved_as))?;
    let mut notices = vec![Notice { agent_id: transfer.from_id.clone(), text: format!("Project transfer {} was accepted.", transfer.id) }];
    if by == By::Person {
        notices.push(Notice {
            agent_id: recipient.id.clone(),
            text: format!("The person accepted project transfer {} for you. The file is in your workspace.", transfer.id),
        });
    }
    Ok((transfer, notices))
}

pub fn decline(db: &Db, root: &Path, id: &str, by: By) -> Result<(Transfer, Vec<Notice>), String> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let transfer = waiting_for(db, root, id, by)?;
    let transfer = close(db, root, &transfer, "declined", None)?;
    let notice = Notice { agent_id: transfer.from_id.clone(), text: format!("Project transfer {} was declined.", transfer.id) };
    Ok((transfer, vec![notice]))
}

// Tools.

pub fn is_member(db: &Db, caller: &str) -> bool {
    db.with(|c| c.prepare_cached("SELECT 1 FROM project_members WHERE agent_id = ?1")?.exists([caller])).unwrap_or(false)
}

/// The project tools, for familiars in at least one project. The rest don't see them.
pub fn definitions(db: &Db, caller: &str) -> Vec<Value> {
    if !is_member(db, caller) {
        return vec![];
    }
    let project = json!({ "type": "string", "description": "Project id or name, from list_projects." });
    vec![
        json!({
            "name": "list_projects",
            "description": "List the projects you're in: their members, their shared files, the files waiting for you to accept, and the files you sent that are still waiting. The person decides who is in each project.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "publish_project_file",
            "description": "Share a file from your workspace with every member of a project. Members copy it into their own workspace with get_project_file. Regular files only, up to 25 MB, no symlinks, and only from inside your workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": project.clone(),
                    "path": { "type": "string", "description": "The file, relative to your workspace." },
                    "name": { "type": "string", "description": "Optional. The name it gets in the project. Defaults to the file's own name." },
                    "replace": { "type": "boolean", "description": "Publish over a project file with the same name. Off by default." }
                },
                "required": ["project", "path"]
            }
        }),
        json!({
            "name": "get_project_file",
            "description": "Copy a project's shared file into your workspace. It never overwrites a file unless you pass replace: true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": project.clone(),
                    "file": { "type": "string", "description": "The file's name or id, from list_projects." },
                    "saveAs": { "type": "string", "description": "Optional. Where to put it, relative to your workspace. Defaults to its name." },
                    "replace": { "type": "boolean", "description": "Overwrite a file already at that path. Off by default." }
                },
                "required": ["project", "file"]
            }
        }),
        json!({
            "name": "send_project_file",
            "description": "Send a file from your workspace to one other member of a project. It doesn't land in their workspace until they or the person accept it; they get a message saying it's waiting. Unaccepted files expire after a week, or when either of you leaves the project. Up to 25 MB.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": project,
                    "familiar": { "type": "string", "description": "The member to send it to, by id or exact name." },
                    "path": { "type": "string", "description": "The file, relative to your workspace." },
                    "note": { "type": "string", "description": "Optional note for the person on the Projects page, up to 500 characters." }
                },
                "required": ["project", "familiar", "path"]
            }
        }),
        json!({
            "name": "accept_project_file",
            "description": "Accept a file another member sent you and save it in your workspace. It never overwrites a file unless you pass replace: true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "transfer": { "type": "string", "description": "The transfer id from the message or list_projects." },
                    "saveAs": { "type": "string", "description": "Optional. Where to put it, relative to your workspace. Defaults to its name." },
                    "replace": { "type": "boolean", "description": "Overwrite a file already at that path. Off by default." }
                },
                "required": ["transfer"]
            }
        }),
        json!({
            "name": "decline_project_file",
            "description": "Decline a file another member sent you. Grimoire deletes its copy and tells the sender.",
            "inputSchema": {
                "type": "object",
                "properties": { "transfer": { "type": "string", "description": "The transfer id from the message or list_projects." } },
                "required": ["transfer"]
            }
        }),
    ]
}

/// What `list_projects` shows a member: names instead of ids where it can, and no paths.
fn listing(db: &Db, caller: &str) -> Result<Value, String> {
    let mine: Vec<Project> = list(db)?.into_iter().filter(|p| p.members.iter().any(|m| m == caller)).collect();
    let mut incoming = Vec::new();
    let mut sent = Vec::new();
    let projects: Vec<Value> = mine
        .iter()
        .map(|p| {
            for t in p.transfers.iter().filter(|t| t.status == "waiting") {
                let entry = json!({ "transfer": t.id, "project": p.name, "file": t.name, "size": format_size(t.size as u64), "status": t.status });
                if t.to_id == caller {
                    let mut entry = entry;
                    entry["from"] = json!(name_of(db, &t.from_id));
                    incoming.push(entry);
                } else if t.from_id == caller {
                    let mut entry = entry;
                    entry["to"] = json!(name_of(db, &t.to_id));
                    sent.push(entry);
                }
            }
            json!({
                "id": p.id,
                "name": p.name,
                "members": p.members.iter().map(|m| json!({ "id": m, "name": name_of(db, m), "you": m == caller })).collect::<Vec<_>>(),
                "files": p.files.iter().map(|f| json!({
                    "id": f.id,
                    "name": f.name,
                    "size": format_size(f.size as u64),
                    "publishedBy": f.published_by.as_deref().map(|id| name_of(db, id)),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "projects": projects, "incoming": incoming, "sentWaiting": sent }))
}

fn text_arg<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn required<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    text_arg(args, name).ok_or_else(|| format!("Give {name}."))
}

/// Runs one project tool for `caller`. Returns the result and messages for other familiars.
pub fn run_tool(db: &Db, root: &Path, caller: &str, tool: &str, args: &Value) -> Result<(String, Vec<Notice>), String> {
    let me = agent(db, caller).map_err(|_| "Only a familiar can use projects.".to_string())?;
    if me.host.is_some() || me.provider.text_only() {
        return Err("Projects are for familiars on this Mac that use tools.".into());
    }
    let replace = args.get("replace").and_then(Value::as_bool).unwrap_or(false);
    match tool {
        "list_projects" => {
            locked_sweep(db, root)?;
            Ok((serde_json::to_string_pretty(&listing(db, caller)?).unwrap_or_default(), vec![]))
        }
        "publish_project_file" => {
            let file = publish(db, root, caller, required(args, "project")?, required(args, "path")?, text_arg(args, "name"), replace)?;
            Ok((format!("Published {} ({}) to the project. Members can copy it with get_project_file.", file.name, format_size(file.size as u64)), vec![]))
        }
        "get_project_file" => {
            let saved = fetch(db, root, caller, required(args, "project")?, required(args, "file")?, text_arg(args, "saveAs"), replace)?;
            Ok((format!("Saved it in your workspace at {saved}."), vec![]))
        }
        "send_project_file" => {
            let (transfer, notice) =
                send(db, root, caller, required(args, "project")?, required(args, "familiar")?, required(args, "path")?, text_arg(args, "note"))?;
            Ok((format!("Sent {}. It waits for {} to accept it, as transfer {}.", transfer.name, name_of(db, &transfer.to_id), transfer.id), vec![notice]))
        }
        "accept_project_file" => {
            let (transfer, notices) = accept(db, root, required(args, "transfer")?, By::Recipient(caller), text_arg(args, "saveAs"), replace)?;
            Ok((format!("Saved {} in your workspace at {}.", transfer.name, transfer.saved_as.unwrap_or_default()), notices))
        }
        "decline_project_file" => {
            let (transfer, notices) = decline(db, root, required(args, "transfer")?, By::Recipient(caller))?;
            Ok((format!("Declined {}.", transfer.name), notices))
        }
        _ => Err(format!("Grimoire has no tool named {tool}.")),
    }
}

/// Puts each notice in its familiar's main chat, shown now and read on its next turn.
fn deliver(app: &AppHandle, db: &Db, notices: Vec<Notice>) {
    use crate::runtime::Sink;
    for notice in notices {
        if let Ok(row) = crate::runtime::hold(db, &notice.agent_id, None, &notice.text, SOURCE) {
            app.message(&row);
        }
    }
}

pub async fn call(ctx: &crate::tools::Context, caller: &str, tool: &str, args: Value) -> Result<String, String> {
    let root = app_root(&ctx.app)?;
    let (db, caller, tool_name) = (ctx.db.clone(), caller.to_string(), tool.to_string());
    let (text, notices) = tokio::task::spawn_blocking(move || run_tool(&db, &root, &caller, &tool_name, &args)).await.map_err(|e| e.to_string())??;
    let changed = tool != "list_projects" || !notices.is_empty();
    deliver(&ctx.app, &ctx.db, notices);
    if changed {
        let _ = ctx.app.emit(CHANGED, ());
    }
    Ok(text)
}

// Commands for the Projects page.

fn changed(app: &AppHandle) {
    let _ = app.emit(CHANGED, ());
}

#[tauri::command]
pub fn project_list(app: AppHandle, state: State<AppState>) -> Result<Vec<Project>, String> {
    if locked_sweep(&state.db, &app_root(&app)?)? {
        changed(&app);
    }
    list(&state.db)
}

#[tauri::command]
pub fn project_create(app: AppHandle, state: State<AppState>, name: String, members: Vec<String>) -> Result<Project, String> {
    let project = create(&state.db, &name, &members)?;
    changed(&app);
    Ok(project)
}

#[tauri::command]
pub fn project_update(app: AppHandle, state: State<AppState>, id: String, name: String, members: Vec<String>) -> Result<Project, String> {
    let project = update(&state.db, &app_root(&app)?, &id, &name, &members)?;
    changed(&app);
    Ok(project)
}

#[tauri::command]
pub fn project_delete(app: AppHandle, state: State<AppState>, id: String) -> Result<(), String> {
    delete(&state.db, &app_root(&app)?, &id)?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn project_remove_file(app: AppHandle, state: State<AppState>, project_id: String, file_id: String) -> Result<(), String> {
    remove_file(&state.db, &app_root(&app)?, &project_id, &file_id)?;
    changed(&app);
    Ok(())
}

#[tauri::command]
pub fn project_accept_transfer(app: AppHandle, state: State<AppState>, id: String, replace: bool) -> Result<Transfer, String> {
    let (transfer, notices) = accept(&state.db, &app_root(&app)?, &id, By::Person, None, replace)?;
    deliver(&app, &state.db, notices);
    changed(&app);
    Ok(transfer)
}

#[tauri::command]
pub fn project_decline_transfer(app: AppHandle, state: State<AppState>, id: String) -> Result<Transfer, String> {
    let (transfer, notices) = decline(&state.db, &app_root(&app)?, &id, By::Person)?;
    deliver(&app, &state.db, notices);
    changed(&app);
    Ok(transfer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Access, Avatar, Provider};

    struct Setup {
        db: Db,
        dir: PathBuf,
        root: PathBuf,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Setup {
        fn ws(&self, id: &str) -> PathBuf {
            self.dir.join(format!("ws-{id}"))
        }
    }

    fn familiar(id: &str, name: &str, workspace: &Path) -> Agent {
        Agent {
            id: id.into(),
            name: name.into(),
            provider: Provider::Claude,
            model: None,
            workspace: workspace.to_string_lossy().into_owned(),
            access: Access::Workspace,
            session_id: None,
            avatar: Avatar::for_seed(id),
            effort: None,
            active_model: None,
            coven_id: None,
            host: None,
            created_at: now_ms(),
        }
    }

    fn setup() -> Setup {
        let dir = std::env::temp_dir().join(format!("grimoire-projects-{}", uuid::Uuid::new_v4()));
        let db = Db::open_in_memory().unwrap();
        init(&db).unwrap();
        init(&db).unwrap();
        let s = Setup { root: dir.join("store"), db, dir };
        for (id, name) in [("a", "Ada"), ("b", "Bo"), ("c", "Cy")] {
            std::fs::create_dir_all(s.ws(id)).unwrap();
            s.db.insert_agent(&familiar(id, name, &s.ws(id))).unwrap();
        }
        s
    }

    fn project(s: &Setup, members: &[&str]) -> Project {
        create(&s.db, "Launch", &members.iter().map(|m| m.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn publishes_and_retrieves_across_workspaces() {
        let s = setup();
        project(&s, &["a", "b"]);
        std::fs::write(s.ws("a").join("plan.md"), "the plan").unwrap();
        let file = publish(&s.db, &s.root, "a", "launch", "plan.md", None, false).unwrap();
        assert_eq!((file.name.as_str(), file.size), ("plan.md", 8));
        assert!(publish(&s.db, &s.root, "a", "Launch", "plan.md", None, false).unwrap_err().contains("replace: true"));

        assert_eq!(fetch(&s.db, &s.root, "b", "Launch", "PLAN.md", Some("docs/plan.md"), false).unwrap(), "docs/plan.md");
        assert_eq!(std::fs::read_to_string(s.ws("b").join("docs/plan.md")).unwrap(), "the plan");
        assert!(fetch(&s.db, &s.root, "b", "Launch", "plan.md", Some("docs/plan.md"), false).unwrap_err().contains("already exists"));

        std::fs::write(s.ws("a").join("plan.md"), "plan two").unwrap();
        publish(&s.db, &s.root, "a", "Launch", "plan.md", None, true).unwrap();
        fetch(&s.db, &s.root, "b", "Launch", "plan.md", Some("docs/plan.md"), true).unwrap();
        assert_eq!(std::fs::read_to_string(s.ws("b").join("docs/plan.md")).unwrap(), "plan two");
        // The replaced copy is gone from the store.
        assert_eq!(std::fs::read_dir(s.root.join(&list(&s.db).unwrap()[0].id)).unwrap().count(), 1);

        // Not a member: no access, even knowing the name.
        assert!(fetch(&s.db, &s.root, "c", "Launch", "plan.md", None, false).unwrap_err().contains("aren't in a project"));
    }

    #[test]
    fn keeps_reads_and_writes_inside_the_workspace() {
        let s = setup();
        project(&s, &["a", "b"]);
        let secret = s.dir.join("secret.txt");
        std::fs::write(&secret, "secret").unwrap();
        std::os::unix::fs::symlink(&secret, s.ws("a").join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&s.dir, s.ws("a").join("out")).unwrap();
        let try_publish = |path: &str| publish(&s.db, &s.root, "a", "Launch", path, None, false).unwrap_err();
        assert!(try_publish("link.txt").contains("symlink"));
        assert!(try_publish("../secret.txt").contains("outside your workspace"));
        assert!(try_publish(secret.to_str().unwrap()).contains("outside your workspace"));
        assert!(try_publish("out/secret.txt").contains("outside your workspace"));
        assert!(try_publish("missing.txt").contains("no file"));

        std::fs::write(s.ws("a").join("ok.txt"), "ok").unwrap();
        publish(&s.db, &s.root, "a", "Launch", "ok.txt", Some("../../evil"), false).unwrap();
        assert!(list(&s.db).unwrap()[0].files.iter().any(|f| f.name == "evil"));

        std::os::unix::fs::symlink(&s.dir, s.ws("b").join("out")).unwrap();
        std::os::unix::fs::symlink(&secret, s.ws("b").join("target.txt")).unwrap();
        let try_fetch = |to: &str| fetch(&s.db, &s.root, "b", "Launch", "evil", Some(to), true).unwrap_err();
        assert!(try_fetch("../escape.txt").contains("without .."));
        assert!(try_fetch("/tmp/escape.txt").contains("without .."));
        assert!(try_fetch("out/escape.txt").contains("symlink"));
        assert!(try_fetch("target.txt").contains("symlink"));
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret");
        assert!(!s.dir.join("escape.txt").exists());
    }

    #[test]
    fn an_open_folder_cannot_be_redirected_by_a_symlink_swap() {
        let s = setup();
        let ws = s.ws("a").canonicalize().unwrap();
        let (dir, file) = parent_folder(&ws, &relative_parts("in/ok").unwrap(), true).unwrap();
        std::fs::rename(ws.join("in"), ws.join("moved")).unwrap();
        std::os::unix::fs::symlink(&s.dir, ws.join("in")).unwrap();
        open_child(&dir, &file, libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY).unwrap();
        assert!(ws.join("moved/ok").exists());
        assert!(!s.dir.join("ok").exists());
        assert!(write_into(&ws, "in/ok", b"no", true).is_err());
    }

    #[test]
    fn bounds_sizes() {
        let s = setup();
        project(&s, &["a", "b"]);
        let big = std::fs::File::create(s.ws("a").join("big.bin")).unwrap();
        big.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(publish(&s.db, &s.root, "a", "Launch", "big.bin", None, false).unwrap_err().contains("at most 25.0 MB"));
        assert!(send(&s.db, &s.root, "a", "Launch", "Bo", "big.bin", None).unwrap_err().contains("at most"));
        assert!(over_quota(MAX_PROJECT_BYTES - 10, 11).is_err());
        assert!(over_quota(MAX_PROJECT_BYTES - 10, 10).is_ok());
    }

    #[test]
    fn sends_to_one_member_who_accepts_into_its_workspace() {
        let s = setup();
        project(&s, &["a", "b", "c"]);
        std::fs::write(s.ws("a").join("draft.md"), "draft").unwrap();
        assert!(send(&s.db, &s.root, "a", "Launch", "Ada", "draft.md", None).unwrap_err().contains("yourself"));
        let (transfer, notice) = send(&s.db, &s.root, "a", "Launch", "bo", "draft.md", Some("please review")).unwrap();
        assert_eq!(notice.agent_id, "b");
        assert!(notice.text.contains(&transfer.id) && !notice.text.contains("please review"));

        // Only the recipient can answer, and nothing lands until it does.
        assert!(accept(&s.db, &s.root, &transfer.id, By::Recipient("c"), None, false).unwrap_err().contains("wasn't sent to you"));
        assert!(!s.ws("b").join("draft.md").exists());
        let listed = listing(&s.db, "b").unwrap();
        assert_eq!(listed["incoming"][0]["from"], "Ada");
        assert!(!listed.to_string().contains("please review"));
        assert!(!notice.text.contains("draft.md"));
        assert_eq!(listing(&s.db, "a").unwrap()["sentWaiting"][0]["to"], "Bo");

        std::fs::write(s.ws("b").join("draft.md"), "mine").unwrap();
        assert!(accept(&s.db, &s.root, &transfer.id, By::Recipient("b"), None, false).unwrap_err().contains("already exists"));
        let (done, notices) = accept(&s.db, &s.root, &transfer.id, By::Recipient("b"), Some("in/draft.md"), false).unwrap();
        assert_eq!((done.status.as_str(), done.saved_as.as_deref()), ("accepted", Some("in/draft.md")));
        assert_eq!(std::fs::read_to_string(s.ws("b").join("in/draft.md")).unwrap(), "draft");
        assert_eq!(std::fs::read_to_string(s.ws("b").join("draft.md")).unwrap(), "mine");
        assert_eq!(notices, vec![Notice { agent_id: "a".into(), text: format!("Project transfer {} was accepted.", transfer.id) }]);
        assert!(accept(&s.db, &s.root, &transfer.id, By::Person, None, true).unwrap_err().contains("already accepted"));
        assert!(!blob(&s.root, &done.project_id, &done.id).exists());

        let (second, _) = send(&s.db, &s.root, "a", "Launch", "c", "draft.md", None).unwrap();
        let (_, notices) = accept(&s.db, &s.root, &second.id, By::Person, None, false).unwrap();
        assert_eq!(notices.len(), 2);
        assert!(notices[1].text.contains("The person accepted project transfer"));
    }

    #[test]
    fn removing_a_member_expires_its_waiting_files() {
        let s = setup();
        let p = project(&s, &["a", "b"]);
        std::fs::write(s.ws("a").join("x.txt"), "x").unwrap();
        let (transfer, _) = send(&s.db, &s.root, "a", "Launch", "b", "x.txt", None).unwrap();
        update(&s.db, &s.root, &p.id, "Launch", &["a".into(), "c".into()]).unwrap();
        assert_eq!(get_transfer(&s.db, &transfer.id).unwrap().status, "expired");
        assert!(!blob(&s.root, &p.id, &transfer.id).exists());
        assert!(accept(&s.db, &s.root, &transfer.id, By::Recipient("b"), None, false).unwrap_err().contains("expired"));
        assert!(run_tool(&s.db, &s.root, "b", "list_projects", &json!({})).unwrap().0.contains("\"projects\": []"));
        assert!(definitions(&s.db, "b").is_empty());
        assert_eq!(definitions(&s.db, "c").len(), TOOL_NAMES.len());

        // Deleting a familiar drops its membership, which expires what it sent.
        let (other, _) = send(&s.db, &s.root, "a", "Launch", "c", "x.txt", None).unwrap();
        s.db.with(|c| c.execute("DELETE FROM agents WHERE id = 'a'", [])).unwrap();
        sweep(&s.db, &s.root).unwrap();
        assert_eq!(get_transfer(&s.db, &other.id).unwrap().status, "expired");
    }

    #[test]
    fn checks_members_and_names() {
        let s = setup();
        let mut away = familiar("r", "Remote", &s.ws("a"));
        away.host = Some("me@mini".into());
        s.db.insert_agent(&away).unwrap();
        let mut local_model = familiar("o", "Llama", &s.ws("a"));
        local_model.provider = Provider::Ollama;
        s.db.insert_agent(&local_model).unwrap();
        assert!(create(&s.db, "X", &["r".into()]).unwrap_err().contains("another Mac"));
        assert!(create(&s.db, "X", &["o".into()]).unwrap_err().contains("without tools"));
        assert!(create(&s.db, "X", &["nope".into()]).unwrap_err().contains("no longer exists"));
        assert!(create(&s.db, "  ", &["a".into()]).is_err());
        project(&s, &["a", "a"]);
        assert_eq!(list(&s.db).unwrap()[0].members, vec!["a"]);
        assert!(create(&s.db, "launch", &["b".into()]).unwrap_err().contains("already exists"));
        assert!(run_tool(&s.db, &s.root, "r", "list_projects", &json!({})).unwrap_err().contains("on this Mac"));
    }

    #[test]
    fn keeps_recent_history_per_project() {
        let s = setup();
        let p = project(&s, &["a", "b"]);
        let other = create(&s.db, "Other", &["a".into()]).unwrap();
        s.db.with(|c| {
            for (i, project) in (0..KEEP_CLOSED + 5).map(|i| (i, &p.id)).chain([(0, &other.id)]) {
                c.execute(
                    "INSERT INTO project_transfers (id, project_id, from_id, to_id, name, size, status, created_at, closed_at) VALUES (?1, ?2, 'a', 'b', 'x', 1, 'accepted', 0, ?3)",
                    params![format!("{project}-{i}"), project, i],
                )?;
            }
            Ok(())
        })
        .unwrap();
        sweep(&s.db, &s.root).unwrap();
        let kept = list(&s.db).unwrap();
        assert_eq!(kept[0].transfers.len() as i64, KEEP_CLOSED);
        assert_eq!(kept[0].transfers.last().unwrap().closed_at, Some(5));
        assert_eq!(kept[1].transfers.len(), 1);
    }

    #[test]
    fn deleting_a_project_removes_its_files() {
        let s = setup();
        let p = project(&s, &["a", "b"]);
        std::fs::write(s.ws("a").join("x.txt"), "x").unwrap();
        let file = publish(&s.db, &s.root, "a", "Launch", "x.txt", None, false).unwrap();
        remove_file(&s.db, &s.root, &p.id, &file.id).unwrap();
        assert!(!blob(&s.root, &p.id, &file.id).exists());
        publish(&s.db, &s.root, "a", "Launch", "x.txt", None, false).unwrap();
        delete(&s.db, &s.root, &p.id).unwrap();
        assert!(!s.root.join(&p.id).exists());
        assert!(list(&s.db).unwrap().is_empty());
    }
}
