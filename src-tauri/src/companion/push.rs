//! Optional notification delivery. Send only routing information to the helper.
use super::{running, Companion};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tab {
    Chat,
    Inbox,
    Drafts,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    platform: String,
    token: String,
}

impl Registration {
    fn valid(&self) -> bool {
        let token = &self.token;
        match self.platform.as_str() {
            "ios" => (64..=200).contains(&token.len()) && token.len().is_multiple_of(2) && token.bytes().all(|c| c.is_ascii_hexdigit()),
            "android" => (20..=4096).contains(&token.len()) && token.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-:.".contains(&c)),
            _ => false,
        }
    }
}

fn helper() -> Option<PathBuf> {
    let path = match std::env::var_os("GRIMOIRE_PUSH_HELPER") {
        Some(path) => PathBuf::from(path),
        None => crate::home().ok()?.join(".config/grimoire/grimoire-push"),
    };
    usable_helper(&path).then_some(path)
}

fn usable_helper(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Require owner execute and reject group or world writes.
        path.metadata().is_ok_and(|m| m.permissions().mode() & 0o122 == 0o100)
    }
    #[cfg(not(unix))]
    true
}

pub(super) fn key(id: &str) -> String {
    format!("phone-push:{id}")
}

impl Companion {
    pub(super) fn push_settings(&self, id: &str, body: Option<&[u8]>) -> Result<Value, String> {
        self.update_push(id, body, helper().is_some())
    }

    fn update_push(&self, id: &str, body: Option<&[u8]>, available: bool) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Update {
            registration: Value,
        }
        let _guard = self.phones_lock.lock().map_err(|_| "Phone list unavailable.")?;
        if !self.tokens.lock().is_ok_and(|tokens| tokens.contains_key(id)) {
            return Err("This phone is no longer paired.".into());
        }
        let key = key(id);
        if let Some(body) = body {
            let update = serde_json::from_slice::<Update>(body).map_err(|_| "Invalid alert settings.")?;
            if update.registration.is_null() {
                self.secrets.delete(&key)?;
            } else {
                if !available {
                    return Err("Set up the push helper on your Mac first.".into());
                }
                let registration = serde_json::from_value::<Registration>(update.registration).map_err(|_| "Invalid registration.")?;
                if !registration.valid() {
                    return Err("Invalid device token.".into());
                }
                self.secrets.set(&key, &serde_json::to_string(&registration).map_err(|e| e.to_string())?)?;
            }
        }
        Ok(json!({"available": available, "enabled": self.secrets.get(&key)?.is_some()}))
    }

    fn forget_rejected(&self, id: &str, target: &Value) {
        let Ok(_guard) = self.phones_lock.lock() else { return };
        let key = key(id);
        let Ok(Some(saved)) = self.secrets.get(&key) else { return };
        // A fresh registration may have arrived while the helper was running.
        if serde_json::from_str::<Registration>(&saved).is_ok_and(|r| target["platform"] == r.platform && target["token"] == r.token) {
            let _ = self.secrets.delete(&key);
        }
    }

    fn destination(&self, id: &str, tab: Tab) -> Option<Value> {
        let _guard = self.phones_lock.lock().ok()?;
        if !self.tokens.lock().ok()?.contains_key(id) {
            return None;
        }
        let saved = self.secrets.get(&key(id)).ok()??;
        let registration: Registration = serde_json::from_str(&saved).ok()?;
        registration.valid().then(|| json!({"platform":registration.platform, "token":registration.token, "tab":tab}))
    }
}

async fn deliver(path: &Path, device_id: &str, destination: &Value) -> std::io::Result<std::process::ExitStatus> {
    let mut command = tokio::process::Command::new(path);
    // Older helpers reject extra JSON fields. Keep their input unchanged.
    command.env_clear().env("GRIMOIRE_PUSH_DEVICE_ID", device_id);
    for name in ["HOME", "PATH", "GRIMOIRE_PUSH_CONFIG"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
        .kill_on_drop(true).spawn()?;
    let mut input = child.stdin.take().ok_or_else(|| std::io::Error::other("Push helper stdin unavailable"))?;
    input.write_all(format!("{destination}\n").as_bytes()).await?;
    drop(input);
    child.wait().await
}

pub(crate) fn notify(tab: Tab) {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let (Some(path), Ok(companion)) = (helper(), running()) else { return };
    if !companion.has_phones() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let Ok(_permit) = LIMIT.acquire().await else { return };
        for phone in companion.phones().unwrap_or_default() {
            let Some(target) = companion.destination(&phone.id, tab) else { continue };
            match tokio::time::timeout(std::time::Duration::from_secs(40), deliver(&path, &phone.id, &target)).await {
                Ok(Ok(status)) if status.success() => {}
                Ok(Ok(status)) if status.code() == Some(3) => companion.forget_rejected(&phone.id, &target),
                _ => eprintln!("Grimoire could not deliver a phone alert. Check the push helper configuration."),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_accept_an_executable_that_others_cant_write() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("push-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"").unwrap();
        for (mode, accepted) in [(0o600, false), (0o700, true), (0o755, true), (0o775, false), (0o707, false)] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(usable_helper(&path), accepted);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn rejected_tokens_are_removed_unless_the_phone_registered_again() {
        let (companion, phone) = super::super::tests::setup_push().await;
        let register = |token: &str| {
            let request = json!({"registration":{"platform":"ios", "token": token.repeat(32)}}).to_string();
            companion.update_push(&phone, Some(request.as_bytes()), true).unwrap();
            companion.destination(&phone, Tab::Chat).unwrap()
        };
        let first = register("a1");
        let next = register("a2");
        companion.forget_rejected(&phone, &first);
        assert_eq!(companion.destination(&phone, Tab::Chat), Some(next.clone()));
        companion.forget_rejected(&phone, &next);
        assert!(companion.destination(&phone, Tab::Chat).is_none());
    }

    #[tokio::test]
    async fn only_the_opted_in_phone_receives_generic_alerts_until_removed() {
        let s = super::super::tests::setup_push().await;
        let (companion, phone) = s;
        let registration = json!({"platform":"ios", "token":"a1".repeat(32)});
        let request = json!({"registration":registration}).to_string();
        let change = |body: &str, available| companion.update_push(&phone, Some(body.as_bytes()), available);
        assert!(change(&request, false).is_err());
        assert!(change(r#"{"registration":{"platform":"ios","token":"bad"}}"#, true).is_err());
        assert!(companion.destination(&phone, Tab::Inbox).is_none());
        assert_eq!(change(&request, true).unwrap(), json!({"enabled":true,"available":true}));
        assert_eq!(companion.destination(&phone, Tab::Inbox), Some(json!({"platform":"ios","token":registration["token"],"tab":"inbox"})));
        assert!(companion.destination("other", Tab::Inbox).is_none());
        change(r#"{"registration":null}"#, false).unwrap();
        assert!(companion.destination(&phone, Tab::Chat).is_none());
        change(&request, true).unwrap();
        companion.remove(&phone).await.unwrap();
        assert!(companion.secrets.get(&key(&phone)).unwrap().is_none());
        assert!(change(&request, true).is_err());
    }
}
