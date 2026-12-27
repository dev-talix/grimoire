//! The person's own MCP server: `grimoire mcp`, started by an agent outside Grimoire such as Claude Code,
//! on this Mac or over SSH. It pairs and removes phones without the window, so a locked screen is no
//! obstacle. It stays off until the person turns it on, in Settings > Phone or with `grimoire mcp on`, which
//! takes the Mac's login password. It turns familiars away, since a paired phone approves what they ask for.
//! That can't stop one that runs commands outside a sandbox, which could also change Grimoire's own files.

use super::{running, Companion, PairingCode, Phone};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) const ENABLED: &str = "companion_mcp";

pub fn definitions() -> Value {
    json!([
        {
            "name": "phone_status",
            "description": "Show the phones paired with Grimoire on this Mac, when each was last seen, and the addresses phones reach it at.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "make_pairing_link",
            "description": "Make a one-time link that pairs a phone with Grimoire on this Mac. It works once, for 10 minutes, and replaces any earlier pairing code. A paired phone can chat with every familiar here and approve what they ask for, so make a link only when the person asks, and give it only to them. Never post it, save it, or send it to anyone else.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "remove_phone",
            "description": "Unpair a phone, which loses access right away and has to pair again to come back. Do this only when the person asks.",
            "inputSchema": {
                "type": "object",
                "properties": { "phone": { "type": "string", "description": "The phone's id or exact name, from phone_status." } },
                "required": ["phone"]
            }
        }
    ])
}

/// Answers a line from `grimoire mcp`, sent by the process `pid`. None when the line isn't from it.
pub async fn answer(line: &str, pid: Option<i32>) -> Option<Value> {
    let request = serde_json::from_str::<Value>(line).ok().filter(|r| r["person"] == true)?;
    let result = match pid {
        Some(pid) if !sandboxed(pid) && !from_grimoire(pid) => match running() {
            Ok(companion) => match request["access"].as_bool() {
                Some(on) => set_access(companion, on, request["password"].as_str().unwrap_or_default(), is_login_password).await,
                None => call(companion, request["tool"].as_str().unwrap_or_default(), &request["arguments"]).await,
            },
            Err(e) => Err(e),
        },
        _ => Err("Familiars and sandboxed commands can't manage phones. The person can do it in Grimoire under Settings > Phone.".into()),
    };
    Some(match result {
        Ok(value) => json!({ "ok": true, "text": format!("{value:#}") }),
        Err(error) => json!({ "ok": false, "error": error }),
    })
}

/// Whether `pid` runs in a macOS sandbox, like a workspace-only Codex familiar's commands. Unlike its
/// parent, a process can't shed that. Also true when the process is gone.
#[cfg(target_os = "macos")]
fn sandboxed(pid: i32) -> bool {
    extern "C" {
        fn sandbox_check(pid: libc::pid_t, operation: *const libc::c_char, filter: libc::c_int, ...) -> libc::c_int;
    }
    unsafe { sandbox_check(pid, std::ptr::null(), 0) != 0 }
}

#[cfg(not(target_os = "macos"))]
fn sandboxed(_pid: i32) -> bool {
    true
}

/// Whether Grimoire started `pid`, directly or through other processes, as it does everything a familiar
/// runs. Also true when that can't be read.
fn from_grimoire(mut pid: i32) -> bool {
    while pid > 1 {
        if pid == std::process::id() as i32 {
            return true;
        }
        let Some(parent) = parent(pid) else { return true };
        pid = parent;
    }
    false
}

#[cfg(target_os = "macos")]
fn parent(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (read == size).then_some(info.pbi_ppid as i32)
}

#[cfg(not(target_os = "macos"))]
fn parent(_pid: i32) -> Option<i32> {
    None
}

/// Turns this server on or off for `grimoire mcp on` and `off`. Turning it on takes the Mac's login
/// password, so a familiar that gets this far still can't do it.
async fn set_access(companion: &Companion, on: bool, password: &str, check: fn(&str) -> bool) -> Result<Value, String> {
    let password = password.to_string();
    if on && !tokio::task::spawn_blocking(move || check(&password)).await.unwrap_or(false) {
        return Err("That isn't the login password for this Mac, so Agent access didn't change.".into());
    }
    companion.set_mcp(on)?;
    companion.actions.changed();
    Ok(json!({ "agentAccess": on }))
}

/// Whether `password` is the login password of the person running Grimoire. macOS takes 2 seconds to
/// refuse a wrong one.
#[cfg(target_os = "macos")]
fn is_login_password(password: &str) -> bool {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    #[repr(C)]
    struct Conversation {
        ask: extern "C" fn(c_int, *const c_void, *mut c_void, *mut c_void) -> c_int,
        data: *mut c_void,
    }
    #[link(name = "pam")]
    extern "C" {
        fn pam_start(service: *const c_char, user: *const c_char, conversation: *const Conversation, handle: *mut *mut c_void) -> c_int;
        fn pam_set_item(handle: *mut c_void, item: c_int, value: *const c_void) -> c_int;
        fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
        fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
    }
    const SUCCESS: c_int = 0;
    const PASSWORD: c_int = 6;
    // The password is set up front, so there's nothing to ask.
    extern "C" fn refuse(_: c_int, _: *const c_void, _: *mut c_void, _: *mut c_void) -> c_int {
        const FAILED: c_int = 6;
        FAILED
    }

    // An account without a password would accept an empty one.
    let Some(password) = CString::new(password).ok().filter(|p| !p.is_empty()) else { return false };
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let (mut names, mut found) = ([0 as c_char; 4096], std::ptr::null_mut());
    unsafe { libc::getpwuid_r(libc::getuid(), &mut entry, names.as_mut_ptr(), names.len(), &mut found) };
    if found.is_null() {
        return false;
    }
    let user: &CStr = unsafe { CStr::from_ptr(entry.pw_name) };
    let conversation = Conversation { ask: refuse, data: std::ptr::null_mut() };
    let mut handle = std::ptr::null_mut();
    unsafe {
        if pam_start(c"checkpw".as_ptr(), user.as_ptr(), &conversation, &mut handle) != SUCCESS {
            return false;
        }
        let mut status = pam_set_item(handle, PASSWORD, password.as_ptr().cast());
        if status == SUCCESS {
            status = pam_authenticate(handle, 0);
        }
        pam_end(handle, status);
        status == SUCCESS
    }
}

#[cfg(not(target_os = "macos"))]
fn is_login_password(_password: &str) -> bool {
    false
}

async fn call(companion: &Arc<Companion>, tool: &str, arguments: &Value) -> Result<Value, String> {
    if !companion.mcp_enabled()? {
        return Err(format!("Grimoire's MCP server is off on {}. The person can turn it on there, in Grimoire under Settings > Phone or with {} on in a terminal, which asks for that Mac's login password.", companion.mac, super::mcp_command()));
    }
    match tool {
        "phone_status" => {
            let status = companion.status()?;
            Ok(json!({
                "mac": companion.mac,
                "phones": status.phones.iter().map(phone_value).collect::<Vec<_>>(),
                "tailscaleAddresses": status.urls,
                "localNetworkAddresses": status.lan.map(|lan| lan.origins).unwrap_or_default(),
                "pairingLinkExpiresAt": status.pairing_expires_at.map(time),
                "problem": status.error,
            }))
        }
        "make_pairing_link" => {
            let code = companion.start_pairing().await?;
            let link = link_value(&companion.mac, &code);
            if link.is_err() {
                companion.cancel_pairing().await?;
            }
            companion.actions.changed();
            link
        }
        "remove_phone" => {
            let wanted = arguments["phone"].as_str().unwrap_or_default().trim();
            let phones = companion.phones()?;
            let named: Vec<&Phone> = phones.iter().filter(|p| p.id == wanted || p.name.eq_ignore_ascii_case(wanted)).collect();
            let phone = match named.as_slice() {
                [phone] => phone,
                [] => return Err("No paired phone has that name or id. phone_status lists them.".into()),
                _ => return Err("More than one phone has that name. Use the id from phone_status.".into()),
            };
            companion.remove(&phone.id).await?;
            Ok(json!({ "removed": phone_value(phone) }))
        }
        _ => Err(format!("Unknown tool {tool}")),
    }
}

/// The pairing link as a web page this Mac serves, which any app can open. The code sits after the #, so
/// opening the page never sends it.
fn link_value(mac: &str, code: &PairingCode) -> Result<Value, String> {
    let origin = code.urls.first().map(String::as_str).unwrap_or_default();
    if origin.is_empty() && code.lan.is_none() {
        return Err(code.error.clone().unwrap_or_else(|| "This Mac has no network address a phone can reach.".into()));
    }
    let mut pairing = json!({ "origin": origin, "code": code.code });
    if let Some(lan) = &code.lan {
        pairing["lan"] = json!(lan);
    }
    let pairing = crate::whatsapp::encode(&pairing.to_string());
    let app = format!("grimoire://pair?p={pairing}");
    let (link, how) = if origin.is_empty() {
        (app.clone(), "Open the link on the phone, on the same Wi-Fi as this Mac.")
    } else {
        (format!("{origin}/pair#{pairing}"), "Open the link on the phone, or on a computer to get a QR code to scan. Both need Tailscale. appLink opens Grimoire directly, for apps that can open it.")
    };
    Ok(json!({ "mac": mac, "link": link, "appLink": app, "expiresAt": time(code.expires_at), "how": how }))
}

fn phone_value(phone: &Phone) -> Value {
    json!({ "id": phone.id, "name": phone.name, "paired": time(phone.created_at), "lastSeen": phone.last_seen.map(time) })
}

fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local).to_rfc3339_opts(chrono::SecondsFormat::Secs, false)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{call as http, setup, setup_with, Offline};
    use super::*;

    #[tokio::test]
    async fn does_nothing_until_the_person_turns_it_on() {
        let s = setup();
        for tool in ["phone_status", "make_pairing_link", "remove_phone"] {
            assert!(call(&s.companion, tool, &json!({ "phone": "Pocket" })).await.unwrap_err().contains("off on Studio"));
        }
        assert!(s.companion.status().unwrap().pairing_expires_at.is_none());
    }

    #[tokio::test]
    async fn turning_it_on_takes_the_login_password_and_off_takes_none() {
        let s = setup();
        let check = |password: &str| password == "right";
        for wrong in ["", "wrong"] {
            assert!(set_access(&s.companion, true, wrong, check).await.unwrap_err().contains("login password"));
            assert!(!s.companion.mcp_enabled().unwrap());
        }
        set_access(&s.companion, true, "right", check).await.unwrap();
        assert!(s.companion.mcp_enabled().unwrap());
        set_access(&s.companion, false, "", check).await.unwrap();
        assert!(!s.companion.mcp_enabled().unwrap());
    }

    #[test]
    fn a_wrong_login_password_is_refused() {
        assert!(!is_login_password(""));
        assert!(!is_login_password("nul\0inside"));
        assert!(!is_login_password(&uuid::Uuid::new_v4().to_string()));
    }

    #[tokio::test]
    async fn a_link_opens_a_page_and_pairs_one_phone_which_can_be_removed() {
        let s = setup();
        s.companion.set_mcp(true).unwrap();
        let made = call(&s.companion, "make_pairing_link", &json!({})).await.unwrap();
        let (page, pairing) = made["link"].as_str().unwrap().split_once("/pair#").unwrap();
        assert_eq!(made["appLink"], format!("grimoire://pair?p={pairing}"));
        let code = s.companion.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        assert_eq!(pairing, crate::whatsapp::encode(&json!({ "origin": page, "code": code }).to_string()));

        let address = page.trim_start_matches("http://");
        assert_eq!(http(address, "GET", "/pair", None, None).await, (200, "<!doctype html>phone".into()));
        assert_eq!(http(address, "POST", "/api/pair", None, Some(json!({ "code": code, "name": "Pocket" }))).await.0, 200);
        assert_eq!(call(&s.companion, "phone_status", &json!({})).await.unwrap()["phones"][0]["name"], "Pocket");

        assert!(call(&s.companion, "remove_phone", &json!({})).await.is_err());
        assert_eq!(call(&s.companion, "remove_phone", &json!({ "phone": "pocket" })).await.unwrap()["removed"]["name"], "Pocket");
        assert!(s.companion.phones().unwrap().is_empty());
    }

    #[tokio::test]
    async fn two_phones_with_one_name_need_an_id() {
        let s = setup();
        s.companion.set_mcp(true).unwrap();
        for _ in 0..2 {
            let code = s.companion.start_pairing().await.unwrap();
            let address = code.urls[0].trim_start_matches("http://");
            assert_eq!(http(address, "POST", "/api/pair", None, Some(json!({ "code": code.code, "name": "Pocket" }))).await.0, 200);
        }
        assert!(call(&s.companion, "remove_phone", &json!({ "phone": "Pocket" })).await.unwrap_err().contains("id"));
        let id = s.companion.phones().unwrap()[1].id.clone();
        call(&s.companion, "remove_phone", &json!({ "phone": id })).await.unwrap();
        assert_eq!(s.companion.phones().unwrap().len(), 1);
    }

    #[test]
    fn links_carry_what_the_phone_reads() {
        let mut code = PairingCode { lan: None, code: "ABCD2345".into(), expires_at: 0, urls: vec!["http://100.64.0.1:47621".into()], error: None };
        // The phone's own test reads this same text, in src/phone/pairing.test.ts.
        assert_eq!(link_value("Studio", &code).unwrap()["link"], "http://100.64.0.1:47621/pair#%7B%22code%22%3A%22ABCD2345%22%2C%22origin%22%3A%22http%3A%2F%2F100.64.0.1%3A47621%22%7D");
        code.urls.clear();
        assert!(link_value("Studio", &code).unwrap_err().contains("no network address"));
        code.lan = Some(super::super::lan::Route { origins: vec!["https://192.168.0.2:47621".into()], pin: "ab".repeat(32) });
        let local = link_value("Studio", &code).unwrap();
        assert_eq!(local["link"], local["appLink"]);
    }

    #[test]
    fn knows_what_grimoire_started() {
        let own = std::process::id() as i32;
        let mut child = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        assert!(from_grimoire(own) && from_grimoire(child.id() as i32));
        let _ = child.kill();
        let _ = child.wait();
        assert!(!from_grimoire(parent(own).unwrap()));
        assert!(from_grimoire(i32::MAX), "a process that can't be read is refused");
    }

    #[tokio::test]
    async fn without_an_address_no_code_is_left_behind() {
        let s = setup_with(Arc::new(Offline));
        s.companion.set_mcp(true).unwrap();
        assert!(call(&s.companion, "make_pairing_link", &json!({})).await.is_err());
        assert!(s.companion.status().unwrap().pairing_expires_at.is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_orphan_is_still_known_to_be_sandboxed() {
        let run = |shell: &mut std::process::Command| {
            let out = shell.args(["-c", "sleep 5 >/dev/null 2>&1 & echo $!"]).output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().parse::<i32>().unwrap()
        };
        let inside = run(std::process::Command::new("/usr/bin/sandbox-exec").args(["-p", "(version 1)(allow default)", "/bin/sh"]));
        let outside = run(&mut std::process::Command::new("/bin/sh"));
        assert_eq!(parent(inside), Some(1), "its shell is gone, so its parent says nothing");
        assert!(sandboxed(inside) && !sandboxed(outside));
        assert!(sandboxed(i32::MAX), "a process that's gone is refused");
        unsafe { libc::kill(inside, libc::SIGTERM); libc::kill(outside, libc::SIGTERM); }
    }

    #[tokio::test]
    async fn only_answers_the_persons_server() {
        assert!(answer(r#"{"agent":"a","token":"t","tool":"make_pairing_link"}"#, None).await.is_none());
        assert!(answer("not json", None).await.is_none());
        for line in [r#"{"person":true,"tool":"make_pairing_link"}"#, r#"{"person":true,"access":true,"password":"right"}"#] {
            assert_eq!(answer(line, Some(std::process::id() as i32)).await.unwrap()["error"].as_str().unwrap().split(' ').next(), Some("Familiars"));
        }
    }
}
