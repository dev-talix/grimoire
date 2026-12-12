//! Read-only Gmail and Slack sources for the daily brief. Each is off until the person connects it in
//! Settings > Channels: Gmail through their own Google desktop OAuth client and a browser sign-in,
//! Slack through a user token they make with only `search:read`.
//!
//! Gmail asks for `gmail.metadata`, which can read labels and headers but no message bodies, and can't
//! send, change, or delete anything. Slack's token is only used for `auth.test` and `search.messages`.
//! Tokens live in the Keychain and travel only in curl's config on stdin. Nothing here logs them or
//! what the mailbox holds. No account is called until the person connects a source or a read is asked for.

use crate::db::{now_ms, Db};
use crate::vault::SecretStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use crate::connectors::{base64url, post_form, wait_for_code};
use crate::daily::{web_link as safe_link, Item};
use std::time::Duration;
use tauri::{AppHandle, State, Url};

/// The most items one read returns.
const MAX_ITEMS: usize = 8;
const TITLE_CHARS: usize = 90;
const DETAIL_CHARS: usize = 160;
const GMAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.metadata";
const SIGN_IN_WAIT: Duration = Duration::from_secs(5 * 60);
/// A token this close to expiring is refreshed before use.
const REFRESH_EARLY_MS: i64 = 60_000;
const GMAIL: &str = "gmail";
const SLACK: &str = "slack";

/// Where the providers are. Tests point these at a local server.
struct Endpoints {
    google_auth: &'static str,
    google_token: String,
    gmail: String,
    slack: String,
}

fn live() -> Endpoints {
    Endpoints {
        google_auth: "https://accounts.google.com/o/oauth2/v2/auth",
        google_token: "https://oauth2.googleapis.com/token".into(),
        gmail: "https://gmail.googleapis.com/gmail/v1/users/me".into(),
        slack: "https://slack.com/api".into(),
    }
}

fn key(source: &str) -> String {
    format!("mailbox:{source}")
}

fn check_source(source: &str) -> Result<&'static str, String> {
    match source {
        GMAIL => Ok(GMAIL),
        SLACK => Ok(SLACK),
        _ => Err(format!("Grimoire has no {source:?} channel. Use gmail or slack.")),
    }
}

fn name(source: &str) -> &'static str {
    if source == GMAIL { "Gmail" } else { "Slack" }
}

/// What the database keeps about a connected source. Tokens stay in the Keychain.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The Gmail address or the Slack user name.
    pub account: String,
    /// The Slack workspace's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
}

fn account(db: &Db, source: &str) -> Option<Account> {
    db.setting(&key(source)).ok().flatten().and_then(|text| serde_json::from_str(&text).ok())
}

#[cfg(test)]
fn connected(db: &Db, source: &str) -> bool {
    check_source(source).is_ok() && account(db, source).is_some()
}

pub async fn read(db: &Db, secrets: &dyn SecretStore, source: &str) -> Result<Vec<Item>, String> {
    read_with(db, secrets, &live(), source).await
}

async fn read_with(db: &Db, secrets: &dyn SecretStore, at: &Endpoints, source: &str) -> Result<Vec<Item>, String> {
    let source = check_source(source)?;
    let Some(account) = account(db, source) else {
        return Err(format!("{} isn't connected. Connect it in Settings > Channels.", name(source)));
    };
    let result = if source == GMAIL {
        read_gmail(db, secrets, at, &account).await
    } else {
        read_slack(secrets, at, &account).await
    }?;
    if self::account(db, source).as_ref() != Some(&account) {
        return Err(format!("The {} connection changed during this check. Try again.", name(source)));
    }
    Ok(result)
}

// Keep Keychain changes and account metadata together, including the end of a token refresh.
static UPDATING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Forgets a source: its Keychain item, then its setting.
fn disconnect(db: &Db, secrets: &dyn SecretStore, source: &str) -> Result<(), String> {
    let source = check_source(source)?;
    let _guard = UPDATING.lock().map_err(|_| "The connection is busy.")?;
    secrets.delete(&key(source)).map_err(|e| format!("Couldn't delete the {} sign-in from the Keychain: {e}", name(source)))?;
    db.with(|c| c.execute("DELETE FROM settings WHERE key = ?1", [key(source)]).map(|_| ()))
}

/// Saves the Keychain item, then the setting, undoing the first if the second fails.
fn save(db: &Db, secrets: &dyn SecretStore, source: &str, secret: &str, account: &Account) -> Result<(), String> {
    let _guard = UPDATING.lock().map_err(|_| "The connection is busy.")?;
    if self::account(db, source).is_some() {
        return Err(format!("Disconnect {} before connecting another account.", name(source)));
    }
    secrets.set(&key(source), secret)?;
    let saved = serde_json::to_string(account).map_err(|e| e.to_string()).and_then(|text| db.set_setting(&key(source), &text));
    if saved.is_err() {
        let _ = secrets.delete(&key(source));
    }
    saved
}

// ---- Text ----

/// One line of plain text: control characters dropped, whitespace collapsed, cut to `max` characters.
fn plain(text: &str, max: usize) -> String {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    let line = words.join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

fn json_of(answer: &crate::connectors::Answer) -> Option<Value> {
    serde_json::from_str(&answer.body).ok()
}

// ---- Gmail ----

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GmailTokens {
    client_id: String,
    /// Google gives desktop clients a secret, though it can't stay secret in an app (RFC 8252, 8.5).
    client_secret: String,
    refresh_token: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    expires_at: i64,
}

fn load_gmail(secrets: &dyn SecretStore) -> Result<GmailTokens, String> {
    let text = secrets.get(&key(GMAIL))?.ok_or("Gmail's sign-in is missing from the Keychain. Connect Gmail again in Settings > Channels.")?;
    serde_json::from_str(&text).map_err(|_| "Gmail's saved sign-in is unreadable. Connect Gmail again in Settings > Channels.".into())
}

/// Checks a pasted Google client id and secret before any sign-in.
fn check_client(client_id: &str, client_secret: &str) -> Result<(), String> {
    let id_ok = client_id.ends_with(".apps.googleusercontent.com") && client_id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !id_ok {
        return Err("Paste the client ID of a Desktop app OAuth client. It ends in .apps.googleusercontent.com.".into());
    }
    if client_secret.is_empty() || !client_secret.chars().all(|c| c.is_ascii_graphic()) {
        return Err("Paste the client secret from the same OAuth client, with no spaces.".into());
    }
    Ok(())
}

/// Google's reason for a refused token request, in words the person can act on.
fn google_refusal(answer: &crate::connectors::Answer) -> String {
    let error = json_of(answer).and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_default();
    match error.as_str() {
        "invalid_grant" => "Gmail's sign-in expired or was revoked. Connect Gmail again in Settings > Channels. Google ends sign-ins after 7 days while the OAuth app is in Testing.".into(),
        "invalid_client" | "unauthorized_client" => "Google didn't accept the OAuth client. Check it's a Desktop app client and connect Gmail again.".into(),
        "" => format!("Google refused the sign-in (HTTP {}).", answer.status),
        other => format!("Google refused the sign-in ({other})."),
    }
}

/// Signs in to Google in the browser with the person's own desktop client, checks Gmail answers, and
/// saves the sign-in. `open` shows the consent page.
async fn connect_gmail(open: impl FnOnce(String) -> Result<(), String>, db: &Db, secrets: &dyn SecretStore, at: &Endpoints, client_id: &str, client_secret: &str) -> Result<(), String> {
    let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
    check_client(client_id, client_secret)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("Could not open the sign-in redirect: {e}"))?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| e.to_string())?.port());
    let verifier = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let challenge = {
        use sha2::{Digest, Sha256};
        base64url(&Sha256::digest(verifier.as_bytes()))
    };
    let state = uuid::Uuid::new_v4().simple().to_string();
    let mut authorize = Url::parse(at.google_auth).expect("static URL");
    authorize.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect.as_str()),
        ("scope", GMAIL_SCOPE),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", state.as_str()),
        ("access_type", "offline"),
        // Asks again, so Google sends a new refresh token after a disconnect.
        ("prompt", "consent"),
    ]);
    open(authorize.into())?;
    let code = tokio::time::timeout(SIGN_IN_WAIT, wait_for_code(&listener, &state, "/"))
        .await.map_err(|_| "The sign-in timed out. Try again.")?
        .map_err(|e| if e.contains("access_denied") { "The Google sign-in was cancelled." } else { "Google couldn't finish signing in. Try again." })?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("code_verifier", verifier.as_str()),
    ];
    let answer = post_form(&at.google_token, &form, None).await?;
    let body = json_of(&answer).filter(|_| (200..300).contains(&answer.status)).ok_or_else(|| google_refusal(&answer))?;
    // Google's consent screen lets people untick a scope, so check what was granted.
    if !body["scope"].as_str().unwrap_or_default().split(' ').any(|s| s == GMAIL_SCOPE) {
        return Err("Google didn't grant access to Gmail. Connect again and leave the Gmail box ticked.".into());
    }
    let (Some(access), Some(refresh)) = (body["access_token"].as_str(), body["refresh_token"].as_str()) else {
        return Err("Google sent no refresh token. Connect again.".into());
    };
    let tokens = GmailTokens {
        client_id: client_id.into(),
        client_secret: client_secret.into(),
        refresh_token: refresh.into(),
        access_token: access.into(),
        expires_at: now_ms() + body["expires_in"].as_i64().unwrap_or(0) * 1000,
    };
    let profile = gmail_get(&format!("{}/profile", at.gmail), access).await?;
    let email = profile["emailAddress"].as_str().filter(|e| e.contains('@')).ok_or("Gmail didn't say which account signed in.")?;
    let text = serde_json::to_string(&tokens).map_err(|e| e.to_string())?;
    save(db, secrets, GMAIL, &text, &Account { account: email.into(), ..Default::default() })
}

/// Serializes refreshes, so two reads at once don't both refresh.
static REFRESHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A Gmail access token, refreshed when it's near its end or `stale` names the one Gmail just refused.
async fn gmail_token(db: &Db, secrets: &dyn SecretStore, at: &Endpoints, stale: Option<&str>) -> Result<String, String> {
    let _turn = REFRESHING.lock().await;
    let mut tokens = load_gmail(secrets)?;
    let fresh = !tokens.access_token.is_empty() && tokens.expires_at - REFRESH_EARLY_MS > now_ms() && stale != Some(tokens.access_token.as_str());
    if fresh {
        return Ok(tokens.access_token);
    }
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", tokens.refresh_token.as_str()),
        ("client_id", tokens.client_id.as_str()),
        ("client_secret", tokens.client_secret.as_str()),
    ];
    let answer = post_form(&at.google_token, &form, None).await?;
    let body = json_of(&answer).filter(|_| (200..300).contains(&answer.status)).ok_or_else(|| google_refusal(&answer))?;
    tokens.access_token = body["access_token"].as_str().filter(|t| !t.is_empty()).ok_or("Google sent no access token.")?.into();
    tokens.expires_at = now_ms() + body["expires_in"].as_i64().unwrap_or(0) * 1000;
    let _guard = UPDATING.lock().map_err(|_| "The connection is busy.")?;
    if account(db, GMAIL).is_none() || load_gmail(secrets)?.refresh_token != tokens.refresh_token {
        return Err("The Gmail connection changed during this check. Try again.".into());
    }
    secrets.set(&key(GMAIL), &serde_json::to_string(&tokens).map_err(|e| e.to_string())?)?;
    Ok(tokens.access_token)
}

/// What a Gmail API error means for the person.
fn gmail_refusal(status: u16, body: &Value) -> String {
    let reason = body["error"]["errors"][0]["reason"].as_str().or(body["error"]["status"].as_str()).unwrap_or_default();
    match (status, reason) {
        (401, _) => "Gmail refused the sign-in. Connect Gmail again in Settings > Channels.".into(),
        (403, "accessNotConfigured" | "SERVICE_DISABLED") => "The Gmail API is off in your Google Cloud project. Turn it on under APIs & Services, then try again.".into(),
        (403, "insufficientPermissions" | "PERMISSION_DENIED") => "Gmail's sign-in can't read the inbox. Connect Gmail again and allow access.".into(),
        (429, _) | (403, "rateLimitExceeded" | "userRateLimitExceeded") => "Gmail is rate limiting reads. Try again in a few minutes.".into(),
        _ => format!("Gmail couldn't be read (HTTP {status})."),
    }
}

async fn gmail_get(url: &str, token: &str) -> Result<Value, String> {
    match gmail_try(url, token).await? {
        Ok(body) => Ok(body),
        Err((status, body)) => Err(gmail_refusal(status, &body)),
    }
}

/// A Gmail GET: the body on success, or the status and body Gmail refused with.
async fn gmail_try(url: &str, token: &str) -> Result<Result<Value, (u16, Value)>, String> {
    let headers = [("Authorization", format!("Bearer {token}")), ("Accept", "application/json".to_string())];
    let answer = crate::connectors::fetch("GET", url, &headers, None).await.map_err(|_| "Couldn't reach Gmail. Check the internet connection.".to_string())?;
    let body = json_of(&answer).unwrap_or(Value::Null);
    if (200..300).contains(&answer.status) {
        if !body.is_object() {
            return Err("Gmail returned an unreadable reply. Try again.".into());
        }
        Ok(Ok(body))
    } else {
        Ok(Err((answer.status, body)))
    }
}

/// The name in a From header, or the address when there's no name.
fn sender(from: &str) -> String {
    let from = from.trim();
    match from.split_once('<') {
        Some((name, address)) => {
            let name = name.trim().trim_matches('"').trim();
            if name.is_empty() { address.trim_end_matches('>').trim().into() } else { name.into() }
        }
        None => from.into(),
    }
}

fn gmail_item(message: &Value, email: &str) -> Item {
    let header = |wanted: &str| {
        message["payload"]["headers"].as_array().into_iter().flatten().find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(wanted))).and_then(|h| h["value"].as_str()).unwrap_or_default()
    };
    let subject = plain(header("Subject"), TITLE_CHARS);
    let from = plain(&sender(header("From")), DETAIL_CHARS - 5);
    let thread = message["threadId"].as_str().filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric()));
    let url = thread.and_then(|thread| {
        let mut link = Url::parse("https://mail.google.com/mail/").expect("static URL");
        link.query_pairs_mut().append_pair("authuser", email);
        link.set_fragment(Some(&format!("all/{thread}")));
        safe_link(link.as_str(), "mail.google.com")
    });
    Item {
        ends_at: None,
        title: if subject.is_empty() { "(no subject)".into() } else { subject },
        detail: if from.is_empty() { "Unread in your inbox".into() } else { format!("From {from}") },
        url,
    }
}

async fn read_gmail(db: &Db, secrets: &dyn SecretStore, at: &Endpoints, account: &Account) -> Result<Vec<Item>, String> {
    let list_url = format!("{}/messages?labelIds=INBOX&labelIds=UNREAD&maxResults={MAX_ITEMS}", at.gmail);
    let mut token = gmail_token(db, secrets, at, None).await?;
    let list = match gmail_try(&list_url, &token).await? {
        Ok(list) => list,
        // An access token can end early, for example after a password change. Refresh once.
        Err((401, _)) => {
            token = gmail_token(db, secrets, at, Some(&token)).await?;
            gmail_get(&list_url, &token).await?
        }
        Err((status, body)) => return Err(gmail_refusal(status, &body)),
    };
    let invalid = "Gmail returned an unreadable message list. Try again.";
    let rows = match list.get("messages") {
        Some(value) => value.as_array().ok_or(invalid)?,
        None if list["resultSizeEstimate"].as_u64().unwrap_or(0) == 0 => return Ok(Vec::new()),
        None => return Err(invalid.into()),
    };
    let mut items = vec![];
    for message in rows.iter().take(MAX_ITEMS) {
        let id = message["id"].as_str().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).ok_or(invalid)?;
        let url = format!("{}/messages/{id}?format=metadata&metadataHeaders=From&metadataHeaders=Subject", at.gmail);
        match gmail_try(&url, &token).await? {
            Ok(full) => items.push(gmail_item(&full, &account.account)),
            // Deleted between the list and now.
            Err((404, _)) => continue,
            Err((status, body)) => return Err(gmail_refusal(status, &body)),
        }
    }
    Ok(items)
}

// ---- Slack ----

/// Checks a pasted Slack token is a user token Grimoire can keep.
fn check_slack_token(token: &str) -> Result<(), String> {
    if token.starts_with("xoxb-") {
        return Err("That's a bot token. Slack's search needs the User OAuth Token, which starts with xoxp-.".into());
    }
    if token.starts_with("xoxe") {
        return Err("That token rotates and expires within a day. Turn off token rotation for the Slack app and paste its User OAuth Token.".into());
    }
    if !token.starts_with("xoxp-") || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Paste the User OAuth Token on its own. It starts with xoxp-.".into());
    }
    Ok(())
}

/// What a Slack error code means for the person.
fn slack_refusal(error: &str) -> String {
    match error {
        "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive" => {
            "Slack refused the token. Make a new User OAuth Token and connect Slack again in Settings > Channels.".into()
        }
        "missing_scope" => "The Slack token can't search. Add the search:read user scope to the Slack app, reinstall it, and paste the new token.".into(),
        "not_allowed_token_type" => "Slack needs a user token here, not a bot token. Paste the User OAuth Token, which starts with xoxp-.".into(),
        "ratelimited" => "Slack is rate limiting searches. Try again in a minute.".into(),
        "" => "Slack sent an unreadable reply.".into(),
        other => format!("Slack refused the search ({other})."),
    }
}

/// Calls a Slack Web API method with the token in a header and returns its body when `ok` is true.
async fn slack_call(at: &Endpoints, method: &str, token: &str, args: &[(&str, &str)]) -> Result<Value, String> {
    let answer = post_form(&format!("{}/{method}", at.slack), args, Some(token)).await.map_err(|_| "Couldn't reach Slack. Check the internet connection.".to_string())?;
    if answer.status == 429 {
        return Err(slack_refusal("ratelimited"));
    }
    let body = json_of(&answer).unwrap_or(Value::Null);
    if body["ok"] == true {
        Ok(body)
    } else {
        Err(slack_refusal(body["error"].as_str().unwrap_or_default()))
    }
}

fn mention_query(user_id: &str) -> String {
    format!("<@{user_id}>")
}

/// Checks the token with Slack, including that it can search, and saves it.
async fn connect_slack(db: &Db, secrets: &dyn SecretStore, at: &Endpoints, token: &str) -> Result<(), String> {
    let token = token.trim();
    check_slack_token(token)?;
    let me = slack_call(at, "auth.test", token, &[]).await?;
    let user_id = me["user_id"].as_str().filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric())).ok_or("Slack didn't say whose token this is.")?;
    slack_call(at, "search.messages", token, &[("query", &mention_query(user_id)), ("count", "1")]).await?;
    let account = Account {
        account: me["user"].as_str().unwrap_or(user_id).into(),
        team: me["team"].as_str().map(String::from),
        user_id: Some(user_id.into()),
    };
    save(db, secrets, SLACK, &json!({ "token": token }).to_string(), &account)
}

/// Slack's message markup as plain text: mentions, channels, and links shown by their labels.
fn slack_text(text: &str, user_id: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let inner = &rest[start + 1..start + end];
        let (target, label) = inner.split_once('|').unwrap_or((inner, ""));
        let shown = if let Some(id) = target.strip_prefix('@') {
            if id == user_id { "@you".to_string() } else if label.is_empty() { "@someone".to_string() } else { format!("@{label}") }
        } else if target.starts_with('#') {
            if label.is_empty() { "#channel".to_string() } else { format!("#{label}") }
        } else if let Some(special) = target.strip_prefix('!') {
            if label.is_empty() { format!("@{}", special.split('^').next().unwrap_or(special)) } else { label.to_string() }
        } else if label.is_empty() {
            target.to_string()
        } else {
            label.to_string()
        };
        out.push_str(&shown);
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn slack_item(found: &Value, user_id: &str) -> Item {
    let who = plain(found["username"].as_str().unwrap_or("Someone"), 40);
    let channel = &found["channel"];
    let place = match channel["name"].as_str() {
        _ if channel["is_im"] == true || channel["is_mpim"] == true => "a direct message".to_string(),
        Some(name) if !name.is_empty() && !name.starts_with('U') && !name.starts_with('W') => format!("#{}", plain(name, 40)),
        _ => "a conversation".to_string(),
    };
    let text = plain(&slack_text(found["text"].as_str().unwrap_or_default(), user_id), DETAIL_CHARS);
    Item {
        ends_at: None,
        title: plain(&format!("{who} in {place}"), TITLE_CHARS),
        detail: if text.is_empty() { "Mentioned you".into() } else { text },
        url: found["permalink"].as_str().and_then(|link| safe_link(link, "slack.com")),
    }
}

async fn read_slack(secrets: &dyn SecretStore, at: &Endpoints, account: &Account) -> Result<Vec<Item>, String> {
    let saved = secrets.get(&key(SLACK))?.ok_or("Slack's token is missing from the Keychain. Connect Slack again in Settings > Channels.")?;
    let token = serde_json::from_str::<Value>(&saved).ok().and_then(|v| v["token"].as_str().map(String::from)).ok_or("Slack's saved token is unreadable. Connect Slack again.")?;
    let user_id = account.user_id.as_deref().ok_or("Slack's saved account is incomplete. Connect Slack again.")?;
    let count = MAX_ITEMS.to_string();
    let args = [("query", mention_query(user_id)), ("count", count), ("sort", "timestamp".into()), ("sort_dir", "desc".into())];
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let body = slack_call(at, "search.messages", &token, &args).await?;
    let matches = body["messages"]["matches"].as_array().ok_or("Slack returned an unreadable search result. Try again.")?;
    Ok(matches.iter().take(MAX_ITEMS).map(|m| slack_item(m, user_id)).collect())
}

// ---- Commands ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    gmail: Option<Account>,
    slack: Option<Account>,
}

fn status(db: &Db) -> Status {
    Status { gmail: account(db, GMAIL), slack: account(db, SLACK) }
}

#[tauri::command]
pub fn mailbox_status(state: State<crate::AppState>) -> Status {
    status(&state.db)
}

#[tauri::command]
pub async fn mailbox_connect_gmail(app: AppHandle, state: State<'_, crate::AppState>, client_id: String, client_secret: String) -> Result<Status, String> {
    let open = |url: String| {
        use tauri_plugin_opener::OpenerExt;
        app.opener().open_url(url, None::<&str>).map_err(|e| format!("Could not open the browser: {e}"))
    };
    use tauri::Listener;
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let listener = app.once("cancel_gmail_sign_in", move |_| { let _ = cancel.send(()); });
    let endpoints = live();
    let result = tokio::select! {
        _ = cancelled => Ok(()),
        result = connect_gmail(open, &state.db, state.secrets.as_ref(), &endpoints, &client_id, &client_secret) => result,
    };
    app.unlisten(listener);
    result?;
    Ok(status(&state.db))
}

#[tauri::command]
pub async fn mailbox_connect_slack(state: State<'_, crate::AppState>, token: String) -> Result<Status, String> {
    connect_slack(&state.db, state.secrets.as_ref(), &live(), &token).await?;
    Ok(status(&state.db))
}

#[tauri::command]
pub fn mailbox_disconnect(state: State<crate::AppState>, source: String) -> Result<Status, String> {
    disconnect(&state.db, state.secrets.as_ref(), &source)?;
    Ok(status(&state.db))
}

/// A read the person asked for, to see what the brief would get.
#[tauri::command]
pub async fn mailbox_preview(state: State<'_, crate::AppState>, source: String) -> Result<Vec<Item>, String> {
    read(&state.db, state.secrets.as_ref(), &source).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryStore;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    const SLACK_TOKEN: &str = "xoxp-1111-2222-abcd";

    /// A local stand-in for Google and Slack. It records each request and answers from the routes.
    #[derive(Clone, Default)]
    struct Fake {
        seen: Arc<Mutex<Vec<(String, String, String)>>>,
        /// Answers by "METHOD /path", each a status and a JSON body. A missing route gets a 404.
        routes: Arc<Mutex<HashMap<String, (u16, Value)>>>,
    }

    impl Fake {
        async fn start(&self) -> Endpoints {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let fake = self.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else { continue };
                    let fake = fake.clone();
                    tokio::spawn(async move {
                        let Ok(request) = crate::http::read_request(&mut stream, 1 << 16, |_| Ok(())).await else { return };
                        let route = format!("{} {}", request.head.method, request.head.path);
                        let auth = request.head.authorization.clone().unwrap_or_default();
                        let body = String::from_utf8_lossy(&request.body).to_string();
                        fake.seen.lock().unwrap().push((route.clone(), auth, format!("{}{}", request.head.query, body)));
                        let (status, reply) = fake.routes.lock().unwrap().get(&route).cloned().unwrap_or((404, json!({ "error": { "code": 404 } })));
                        let status = match status {
                            200 => "200 OK",
                            401 => "401 Unauthorized",
                            403 => "403 Forbidden",
                            429 => "429 Too Many Requests",
                            400 => "400 Bad Request",
                            _ => "404 Not Found",
                        };
                        crate::http::reply(&mut stream, status, "application/json", reply.to_string().as_bytes()).await;
                    });
                }
            });
            Endpoints { google_auth: "https://accounts.google.com/o/oauth2/v2/auth", google_token: format!("{base}/token"), gmail: format!("{base}/gmail"), slack: format!("{base}/api") }
        }

        fn route(&self, route: &str, status: u16, body: Value) {
            self.routes.lock().unwrap().insert(route.into(), (status, body));
        }

        fn seen(&self, route: &str) -> Vec<(String, String)> {
            self.seen.lock().unwrap().iter().filter(|(r, _, _)| r == route).map(|(_, a, b)| (a.clone(), b.clone())).collect()
        }
    }

    fn gmail_tokens(access: &str, expires_at: i64) -> String {
        serde_json::to_string(&GmailTokens { client_id: "1-abc.apps.googleusercontent.com".into(), client_secret: "GOCSPX-s".into(), refresh_token: "r-1".into(), access_token: access.into(), expires_at }).unwrap()
    }

    fn message(id: &str, subject: &str, from: &str) -> Value {
        json!({ "id": id, "threadId": format!("t{id}"), "payload": { "headers": [{ "name": "Subject", "value": subject }, { "name": "From", "value": from }] } })
    }

    #[tokio::test]
    async fn nothing_is_connected_or_called_until_set_up() {
        let db = Db::open_in_memory().unwrap();
        let secrets = MemoryStore::new();
        let fake = Fake::default();
        let at = fake.start().await;
        assert!(!connected(&db, "gmail") && !connected(&db, "slack") && !connected(&db, "telegram"));
        let error = read_with(&db, &secrets, &at, "gmail").await.unwrap_err();
        assert!(error.contains("isn't connected"), "{error}");
        assert!(read_with(&db, &secrets, &at, "imap").await.unwrap_err().contains("no \"imap\" channel"));
        assert!(fake.seen.lock().unwrap().is_empty(), "no account calls before setup");
    }

    #[tokio::test]
    async fn gmail_reads_unread_inbox_headers_with_a_refresh() {
        let db = Db::open_in_memory().unwrap();
        let secrets = MemoryStore::new();
        let fake = Fake::default();
        let at = fake.start().await;
        save(&db, &secrets, GMAIL, &gmail_tokens("old", 0), &Account { account: "me@example.com".into(), ..Default::default() }).unwrap();
        assert!(connected(&db, "gmail"));
        fake.route("POST /token", 200, json!({ "access_token": "new", "expires_in": 3600 }));
        let ids: Vec<Value> = (1..=10).map(|n| json!({ "id": format!("m{n}"), "threadId": format!("tm{n}") })).collect();
        fake.route("GET /gmail/messages", 200, json!({ "messages": ids }));
        fake.route("GET /gmail/messages/m1", 200, message("m1", "Lunch\non Friday?", "\"Jane Doe\" <jane@example.com>"));
        fake.route("GET /gmail/messages/m2", 200, message("m2", "", "bob@example.com"));
        for n in 3..=10 {
            fake.route(&format!("GET /gmail/messages/m{n}"), 200, message(&format!("m{n}"), &"x".repeat(200), "<a@b.c>"));
        }
        // m4 was deleted after the list.
        fake.route("GET /gmail/messages/m4", 404, json!({}));

        let items = read_with(&db, &secrets, &at, "gmail").await.unwrap();
        assert_eq!(items.len(), 7, "8 listed, one gone");
        assert_eq!(items[0], Item { ends_at: None, title: "Lunch on Friday?".into(), detail: "From Jane Doe".into(), url: Some("https://mail.google.com/mail/?authuser=me%40example.com#all/tm1".into()) });
        assert_eq!((items[1].title.as_str(), items[1].detail.as_str()), ("(no subject)", "From bob@example.com"));
        assert_eq!(items[2].title.chars().count(), TITLE_CHARS);
        assert!(items[2].title.ends_with('…'));

        let (_, list_query) = &fake.seen("GET /gmail/messages")[0];
        assert_eq!(list_query, "labelIds=INBOX&labelIds=UNREAD&maxResults=8");
        assert!(fake.seen("GET /gmail/messages/m1").iter().all(|(auth, query)| auth == "Bearer new" && query.contains("format=metadata")));
        assert!(fake.seen("GET /gmail/messages/m9").is_empty(), "stops at 8");
        let (_, refresh) = &fake.seen("POST /token")[0];
        assert!(refresh.contains("grant_type=refresh_token") && refresh.contains("refresh_token=r-1"));
        let saved: GmailTokens = serde_json::from_str(&secrets.get(&key(GMAIL)).unwrap().unwrap()).unwrap();
        assert_eq!(saved.access_token, "new");
        assert!(!db.setting(&key(GMAIL)).unwrap().unwrap().contains("r-1"), "tokens stay out of the database");

        // A fresh token is used as is.
        read_with(&db, &secrets, &at, "gmail").await.unwrap();
        assert_eq!(fake.seen("POST /token").len(), 1);
    }

    #[tokio::test]
    async fn gmail_failures_are_errors_not_empty() {
        let db = Db::open_in_memory().unwrap();
        let secrets = MemoryStore::new();
        let fake = Fake::default();
        let at = fake.start().await;
        save(&db, &secrets, GMAIL, &gmail_tokens("ok", now_ms() + 3_600_000), &Account { account: "me@example.com".into(), ..Default::default() }).unwrap();

        fake.route("GET /gmail/messages", 403, json!({ "error": { "errors": [{ "reason": "accessNotConfigured" }] } }));
        assert!(read_with(&db, &secrets, &at, "gmail").await.unwrap_err().contains("Gmail API is off"));

        // A refused token gets one refresh; a revoked refresh token says to connect again.
        fake.route("GET /gmail/messages", 401, json!({}));
        fake.route("POST /token", 400, json!({ "error": "invalid_grant" }));
        let error = read_with(&db, &secrets, &at, "gmail").await.unwrap_err();
        assert!(error.contains("expired or was revoked") && !error.contains("r-1"), "{error}");
        assert_eq!(fake.seen("POST /token").len(), 1);

        fake.route("GET /gmail/messages", 200, json!({"messages": "bad"}));
        assert!(read_with(&db, &secrets, &at, "gmail").await.unwrap_err().contains("unreadable"));
        fake.route("GET /gmail/messages", 200, json!({}));
        assert_eq!(read_with(&db, &secrets, &at, "gmail").await.unwrap(), vec![], "an empty inbox is empty");

        secrets.delete(&key(GMAIL)).unwrap();
        assert!(read_with(&db, &secrets, &at, "gmail").await.unwrap_err().contains("missing from the Keychain"));
    }

    #[tokio::test]
    async fn gmail_signs_in_through_the_loopback_redirect() {
        let db = Db::open_in_memory().unwrap();
        let secrets = MemoryStore::new();
        let fake = Fake::default();
        let at = fake.start().await;
        fake.route("GET /gmail/profile", 200, json!({ "emailAddress": "me@example.com" }));

        assert!(connect_gmail(|_| Ok(()), &db, &secrets, &at, "nope", "s").await.unwrap_err().contains("Desktop app"));

        // The browser comes back with the code, as Google would send it.
        let browser = |outcome: &'static str| {
            move |url: String| {
                let url = Url::parse(&url).unwrap();
                let pairs: HashMap<String, String> = url.query_pairs().into_owned().collect();
                assert_eq!(pairs["scope"], GMAIL_SCOPE);
                assert_eq!(pairs["code_challenge_method"], "S256");
                assert!(pairs["redirect_uri"].starts_with("http://127.0.0.1:"));
                let back = format!("{}/?{outcome}&state={}", pairs["redirect_uri"], pairs["state"]);
                tokio::spawn(async move { crate::connectors::fetch("GET", &back, &[], None).await });
                Ok(())
            }
        };

        let error = connect_gmail(browser("error=access_denied"), &db, &secrets, &at, "1-abc.apps.googleusercontent.com", "GOCSPX-s").await.unwrap_err();
        assert_eq!(error, "The Google sign-in was cancelled.");

        fake.route("POST /token", 200, json!({ "access_token": "a", "refresh_token": "r", "expires_in": 3600, "scope": "openid" }));
        let error = connect_gmail(browser("code=c1"), &db, &secrets, &at, "1-abc.apps.googleusercontent.com", "GOCSPX-s").await.unwrap_err();
        assert!(error.contains("didn't grant access to Gmail"), "{error}");
        assert!(!connected(&db, "gmail"));

        fake.route("POST /token", 200, json!({ "access_token": "a", "refresh_token": "r", "expires_in": 3600, "scope": GMAIL_SCOPE }));
        connect_gmail(browser("code=c2"), &db, &secrets, &at, " 1-abc.apps.googleusercontent.com ", "GOCSPX-s").await.unwrap();
        assert!(connected(&db, "gmail"));
        assert_eq!(status(&db).gmail.unwrap().account, "me@example.com");
        let (_, exchange) = fake.seen("POST /token").pop().unwrap();
        assert!(exchange.contains("code=c2") && exchange.contains("code_verifier=") && exchange.contains("client_secret=GOCSPX-s"));

        disconnect(&db, &secrets, "gmail").unwrap();
        assert!(!connected(&db, "gmail"));
        assert!(secrets.get(&key(GMAIL)).unwrap().is_none());
    }

    #[tokio::test]
    async fn slack_connects_and_reads_mentions() {
        let db = Db::open_in_memory().unwrap();
        let secrets = MemoryStore::new();
        let fake = Fake::default();
        let at = fake.start().await;

        for (token, why) in [("xoxb-1-2", "bot token"), ("xoxe.xoxp-1-2", "rotates"), ("xoxp-1 2", "on its own"), ("", "on its own")] {
            assert!(connect_slack(&db, &secrets, &at, token).await.unwrap_err().contains(why), "{token}");
        }
        assert!(fake.seen.lock().unwrap().is_empty(), "bad tokens never reach Slack");

        fake.route("POST /api/auth.test", 200, json!({ "ok": true, "user": "grace", "team": "Acme", "user_id": "W123" }));
        fake.route("POST /api/search.messages", 200, json!({ "ok": false, "error": "missing_scope" }));
        assert!(connect_slack(&db, &secrets, &at, SLACK_TOKEN).await.unwrap_err().contains("search:read"));
        assert!(!connected(&db, "slack"));

        let matches = json!([
            { "username": "ana", "channel": { "name": "general" }, "text": "<@W123> can you look at <https://example.com/x|the doc> &amp; <#C1|ops>? <!here>", "permalink": "https://acme.slack.com/archives/C1/p1" },
            { "username": "bo", "channel": { "name": "W123", "is_im": true }, "text": "hi <@U9> and <@W123>", "permalink": "http://acme.slack.com/archives/D1/p2" },
            { "username": "cy", "channel": { "name": "x" }, "text": "", "permalink": "https://evil.example/slack.com" },
        ]);
        fake.route("POST /api/search.messages", 200, json!({ "ok": true, "messages": { "matches": matches } }));
        connect_slack(&db, &secrets, &at, SLACK_TOKEN).await.unwrap();
        assert!(connected(&db, "slack"));
        assert!(!db.setting(&key(SLACK)).unwrap().unwrap().contains("xoxp"), "the token stays out of the database");

        let items = read_with(&db, &secrets, &at, "slack").await.unwrap();
        assert_eq!(items[0], Item { ends_at: None, title: "ana in #general".into(), detail: "@you can you look at the doc & #ops? @here".into(), url: Some("https://acme.slack.com/archives/C1/p1".into()) });
        assert_eq!(items[1], Item { ends_at: None, title: "bo in a direct message".into(), detail: "hi @someone and @you".into(), url: None });
        assert_eq!((items[2].detail.as_str(), items[2].url.clone()), ("Mentioned you", None));
        let (auth, args) = fake.seen("POST /api/search.messages").pop().unwrap();
        assert_eq!(auth, format!("Bearer {SLACK_TOKEN}"));
        assert_eq!(args, "query=%3C%40W123%3E&count=8&sort=timestamp&sort_dir=desc");
        assert!(!args.contains("xoxp"), "the token goes in the header only");

        fake.route("POST /api/search.messages", 200, json!({ "ok": true }));
        assert!(read_with(&db, &secrets, &at, "slack").await.unwrap_err().contains("unreadable"));
        fake.route("POST /api/search.messages", 200, json!({ "ok": false, "error": "token_revoked" }));
        assert!(read_with(&db, &secrets, &at, "slack").await.unwrap_err().contains("connect Slack again"));
        fake.route("POST /api/search.messages", 429, json!({}));
        assert!(read_with(&db, &secrets, &at, "slack").await.unwrap_err().contains("rate limiting"));

        disconnect(&db, &secrets, "slack").unwrap();
        assert!(!connected(&db, "slack") && secrets.get(&key(SLACK)).unwrap().is_none());
    }

    #[test]
    fn keeps_text_plain_and_links_safe() {
        assert_eq!(plain(" a\tb\u{7}\n\nc ", 10), "a b c");
        assert_eq!(plain("abcdefghij", 5), "abcd…");
        assert_eq!(sender("Jane <j@x.com>"), "Jane");
        assert_eq!(sender("<j@x.com>"), "j@x.com");
        assert_eq!(safe_link("https://acme.enterprise.slack.com/a", "slack.com").as_deref(), Some("https://acme.enterprise.slack.com/a"));
        for bad in ["http://acme.slack.com/a", "https://slack.com.evil.io/a", "https://user@acme.slack.com/a", "javascript:alert(1)", "https://notslack.com/a"] {
            assert_eq!(safe_link(bad, "slack.com"), None, "{bad}");
        }
        assert_eq!(slack_text("unclosed <@W1", "W1"), "unclosed <@W1");
    }
}
