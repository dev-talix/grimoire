//! The sign-in an outside app goes through: OAuth with PKCE, as MCP clients expect it. An app registers
//! itself, sends the person's browser to a page here, and gets a token once the person types the approval
//! code Grimoire shows on the Mac. Nothing in this file keeps state; `Outside` holds codes and tokens.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use tauri::Url;

const MAX_REDIRECTS: usize = 5;
const MAX_REDIRECT_CHARS: usize = 512;
/// It travels in the sign-in link, which has to fit in `http::HEAD_LIMIT`.
const MAX_CLIENT_ID: usize = 4096;
const SCOPE: &str = "familiars";

/// The address of the MCP server on `origin`.
pub fn resource(origin: &str) -> String {
    format!("{origin}/mcp")
}

pub fn resource_metadata(origin: &str) -> Value {
    json!({
        "resource": resource(origin),
        "authorization_servers": [origin],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
        "resource_name": "Grimoire",
    })
}

pub fn server_metadata(origin: &str) -> Value {
    json!({
        "issuer": origin,
        "authorization_endpoint": format!("{origin}/oauth/authorize"),
        "token_endpoint": format!("{origin}/oauth/token"),
        "registration_endpoint": format!("{origin}/oauth/register"),
        "revocation_endpoint": format!("{origin}/oauth/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": [SCOPE],
        "authorization_response_iss_parameter_supported": true,
    })
}

/// The fields of a query string or a posted form. A field given twice counts as missing.
pub fn fields(text: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut twice = Vec::new();
    let Ok(url) = Url::parse(&format!("http://form/?{}", text.replace('#', "%23"))) else { return fields };
    for (key, value) in url.query_pairs() {
        if fields.insert(key.to_string(), value.to_string()).is_some() {
            twice.push(key.to_string());
        }
    }
    fields.retain(|key, _| !twice.contains(key));
    fields
}

/// An app that wants in. Anyone may register, so the client id simply carries the registration, and each use
/// checks it again. Grimoire knows the app by all of it (see `app_id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    /// Random, to tell apart two copies of one app, like Claude Code on two computers.
    pub nonce: String,
    pub name: String,
    pub redirects: Vec<String>,
}

/// Where a browser may be sent after sign-in: an https page, or this computer.
fn redirect(uri: &str) -> Option<Url> {
    if uri.chars().count() > MAX_REDIRECT_CHARS || uri.contains('#') {
        return None;
    }
    let url = Url::parse(uri).ok()?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    let safe = url.scheme() == "https" || (url.scheme() == "http" && local);
    (safe && url.host_str().is_some() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

/// Whether the app registered `uri`. A command-line app listens on whatever port is free, so an address on
/// this computer may differ in its port (RFC 8252 7.3).
fn registered(app: &App, uri: &str) -> bool {
    let Some(given) = redirect(uri) else { return false };
    app.redirects.iter().filter_map(|known| redirect(known)).any(|mut known| {
        if known.scheme() == "http" && given.scheme() == "http" {
            let _ = known.set_port(given.port());
        }
        known == given
    })
}

impl App {
    fn valid(&self) -> bool {
        crate::link::valid_id(&self.nonce)
            && crate::link::clean_mac_name(&self.name).as_deref() == Some(self.name.as_str())
            && (1..=MAX_REDIRECTS).contains(&self.redirects.len())
            && self.redirects.iter().all(|uri| redirect(uri).is_some())
    }

    pub fn client_id(&self) -> String {
        URL_SAFE_NO_PAD.encode(json!(self).to_string())
    }

    pub fn from_client_id(client_id: &str) -> Option<App> {
        if client_id.len() > MAX_CLIENT_ID {
            return None;
        }
        serde_json::from_slice::<App>(&URL_SAFE_NO_PAD.decode(client_id).ok()?).ok().filter(App::valid)
    }
}

/// The id Grimoire keeps an app under. It covers the app's name and addresses, so a client id that copies
/// another app's but sends the browser elsewhere is another app.
pub fn app_id(client_id: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(client_id.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Answers a registration (RFC 7591) with the app's client id.
pub fn register(body: &[u8]) -> Result<Value, Value> {
    #[derive(Deserialize)]
    struct Metadata {
        #[serde(default)]
        client_name: Option<String>,
        #[serde(default)]
        redirect_uris: Vec<String>,
    }
    let refuse = |error: &str, why: &str| json!({ "error": error, "error_description": why });
    let metadata: Metadata = serde_json::from_slice(body).map_err(|_| refuse("invalid_client_metadata", "Send the app's name and redirect_uris as JSON."))?;
    let app = App {
        nonce: uuid::Uuid::new_v4().to_string(),
        name: metadata.client_name.as_deref().and_then(crate::link::clean_mac_name).unwrap_or_else(|| "An outside app".into()),
        redirects: metadata.redirect_uris,
    };
    let client_id = app.client_id();
    if !app.valid() || client_id.len() > MAX_CLIENT_ID {
        return Err(refuse("invalid_redirect_uri", "Register 1 to 5 redirect URIs. Each must be https, or http on localhost, 127.0.0.1 or [::1]."));
    }
    Ok(json!({
        "client_id": client_id,
        "client_name": app.name,
        "redirect_uris": app.redirects,
        "grant_types": ["authorization_code"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    }))
}

/// A sign-in link that passed every check.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub app: App,
    pub client_id: String,
    pub redirect: String,
    pub challenge: String,
    pub state: Option<String>,
}

/// Checks the fields of a sign-in link to `origin`, or says what's wrong with it. The browser stays here
/// either way until the person chooses: anyone can register an address, so going back to it on an error
/// would let any link through this Mac's name lead anywhere.
pub fn asked(fields: &HashMap<String, String>, origin: &str) -> Result<Asked, &'static str> {
    let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
    let client_id = field("client_id");
    let app = App::from_client_id(&client_id).ok_or("Grimoire doesn't recognize this app. Start the sign-in again from the app.")?;
    let redirect = field("redirect_uri");
    if !registered(&app, &redirect) {
        return Err("This link would send you to an address the app didn't register, so Grimoire stopped it.");
    }
    let challenge = field("code_challenge");
    let hashed = challenge.len() == 43 && challenge.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if field("response_type") != "code" || field("code_challenge_method") != "S256" || !hashed {
        return Err("This app signs in a way Grimoire doesn't support. It needs OAuth with PKCE and S256.");
    }
    if !right_resource(fields, origin) {
        return Err("This link is for another server. Check the address you gave the app.");
    }
    Ok(Asked { app, client_id, redirect, challenge, state: fields.get("state").cloned() })
}

/// Whether a request that names a resource means the one on `origin`.
pub fn right_resource(fields: &HashMap<String, String>, origin: &str) -> bool {
    fields.get("resource").is_none_or(|named| named.trim_end_matches('/') == resource(origin))
}

impl Asked {
    /// The app's own address, with `name` set to `value`: a code, or an error.
    pub fn back(&self, origin: &str, name: &str, value: &str) -> String {
        let Ok(mut url) = Url::parse(&self.redirect) else { return origin.to_string() };
        url.query_pairs_mut().append_pair(name, value).append_pair("iss", origin);
        if let Some(state) = &self.state {
            url.query_pairs_mut().append_pair("state", state);
        }
        url.to_string()
    }

    fn redirect_host(&self) -> String {
        host_of(&self.redirect)
    }
}

/// The host in an address, with its port if it has one.
pub fn host_of(uri: &str) -> String {
    let Ok(url) = Url::parse(uri) else { return String::new() };
    let host = url.host_str().unwrap_or_default();
    url.port().map_or_else(|| host.to_string(), |port| format!("{host}:{port}"))
}

/// For every page here. It sets no `form-action`: browsers apply that to the redirect after a form too, and
/// this one goes to the app.
pub const PAGE_HEADERS: [(&str, &str); 5] = [
    ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'"),
    ("X-Frame-Options", "DENY"),
    ("Cache-Control", "no-store"),
    ("Referrer-Policy", "no-referrer"),
    ("X-Content-Type-Options", "nosniff"),
];

const STYLE: &str = ":root{color-scheme:light dark;--bg:#f6f1e7;--card:#fffdf8;--text:#2c2620;--muted:#6f6558;--line:#ddd3c2;--accent:#5b3f8c;--danger:#a3352b}\
@media(prefers-color-scheme:dark){:root{--bg:#17141c;--card:#211d28;--text:#eee7dc;--muted:#a89f93;--line:#3a3444;--accent:#b79be8;--danger:#ef8f84}}\
*{box-sizing:border-box}body{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;background:var(--bg);color:var(--text);font:16px/1.5 -apple-system,system-ui,sans-serif}\
main{width:100%;max-width:420px;padding:28px;border:1px solid var(--line);border-radius:16px;background:var(--card)}\
h1{margin:0 0 12px;font:600 24px/1.25 ui-serif,Georgia,serif;overflow-wrap:anywhere}p{margin:0 0 14px;color:var(--muted);overflow-wrap:anywhere}strong{color:var(--text)}\
label{display:block;margin:20px 0 6px;font-weight:600}input[name=approval]{width:100%;padding:12px;border:1px solid var(--line);border-radius:10px;background:var(--bg);color:var(--text);font:600 22px/1.2 ui-monospace,monospace;letter-spacing:.14em;text-transform:uppercase}form p{margin-top:12px}\
.error{color:var(--danger);font-weight:600}.actions{display:flex;gap:16px;align-items:center;margin-top:18px}button{padding:11px 20px;border:0;border-radius:10px;background:var(--accent);color:var(--card);font:inherit;font-weight:600;cursor:pointer}a{color:var(--muted)}\
:focus-visible{outline:2px solid var(--accent);outline-offset:2px}";

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>",
        escaped(title)
    )
}

pub fn error_page(text: &str) -> String {
    page("Grimoire", &format!("<h1>This sign-in can't go on</h1><p>{}</p>", escaped(text)))
}

/// The page that asks for the approval code. `error` says what was wrong with the last one.
pub fn approval_page(asked: &Asked, origin: &str, error: Option<&str>) -> String {
    let hidden = |name: &str, value: &str| format!("<input type=\"hidden\" name=\"{name}\" value=\"{}\">", escaped(value));
    let mut form = [
        hidden("client_id", &asked.client_id),
        hidden("redirect_uri", &asked.redirect),
        hidden("response_type", "code"),
        hidden("code_challenge", &asked.challenge),
        hidden("code_challenge_method", "S256"),
    ]
    .concat();
    if let Some(state) = &asked.state {
        form += &hidden("state", state);
    }
    let error = error.map(|e| format!("<p class=\"error\" role=\"alert\">{}</p>", escaped(e))).unwrap_or_default();
    let title = format!("Connect {} to Grimoire", asked.app.name);
    page(
        &title,
        &format!(
            "<h1>{}</h1><p>This app wants to reach the familiars on <strong>{}</strong>. After you connect it, your browser goes to <strong>{}</strong>.</p>\
             <p>Only go on if you started this from the app yourself.</p>\
             <form method=\"post\" action=\"/oauth/authorize\">{form}<label for=\"approval\">Approval code</label>\
             <input id=\"approval\" name=\"approval\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" maxlength=\"16\" required autofocus>\
             {error}<p>On that Mac, open Grimoire, then Settings, Outside agents, to get a code. It also sets what the app may do.</p>\
             <div class=\"actions\"><button type=\"submit\">Connect</button><a href=\"{}\">Cancel</a></div></form>",
            escaped(&title),
            escaped(&host_of(origin)),
            escaped(&asked.redirect_host()),
            escaped(&asked.back(origin, "error", "access_denied")),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "https://studio.tail1234.ts.net:10000";
    const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    fn client(redirects: &[&str]) -> String {
        register(json!({ "client_name": "Grok Bot", "redirect_uris": redirects }).to_string().as_bytes()).unwrap()["client_id"].as_str().unwrap().into()
    }

    fn link(changes: &[(&str, &str)]) -> HashMap<String, String> {
        let mut fields: HashMap<String, String> = [
            ("client_id", client(&["https://grok.com/callback?via=mcp"]).as_str()),
            ("redirect_uri", "https://grok.com/callback?via=mcp"),
            ("response_type", "code"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("state", "a b&c"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        fields.extend(changes.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        fields
    }

    #[test]
    fn registers_only_safe_addresses() {
        for bad in ["http://grok.com/cb", "javascript:alert(1)", "grokbot://cb", "https://user:pw@grok.com/cb", "https://grok.com/cb#x", "http://localhost.evil.com/cb", "nonsense"] {
            assert_eq!(register(json!({ "redirect_uris": [bad] }).to_string().as_bytes()).unwrap_err()["error"], "invalid_redirect_uri", "{bad}");
            // A client id made by hand gets no further.
            let forged = App { nonce: "x".into(), name: "x".into(), redirects: vec![bad.into()] }.client_id();
            assert_eq!(App::from_client_id(&forged), None, "{bad}");
        }
        assert!(register(b"{}").is_err() && register(b"nope").is_err());
        let named = |name: &str| register(json!({ "client_name": name, "redirect_uris": ["https://a.b/c"] }).to_string().as_bytes()).unwrap()["client_name"].clone();
        assert_eq!((named(" Grok Bot "), named("bad\nname")), (json!("Grok Bot"), json!("An outside app")));
        assert_ne!(client(&["https://a.b/c"]), client(&["https://a.b/c"]), "two copies of an app stay apart");
    }

    #[test]
    fn a_link_that_names_another_address_never_leaves_the_page() {
        assert!(asked(&link(&[]), ORIGIN).is_ok());
        for uri in ["https://grok.com/callback", "https://grok.com.evil.com/callback?via=mcp", "https://evil.com/", ""] {
            assert!(asked(&link(&[("redirect_uri", uri)]), ORIGIN).is_err(), "{uri}");
        }
        assert!(asked(&link(&[("client_id", "junk")]), ORIGIN).is_err());
        // A command-line app picks its port as it starts.
        let local = client(&["http://127.0.0.1:1234/cb"]);
        let with = |uri: &str| asked(&link(&[("client_id", &local), ("redirect_uri", uri)]), ORIGIN).is_ok();
        assert!(with("http://127.0.0.1:59999/cb"));
        assert!(!with("http://127.0.0.1:1234/other") && !with("http://localhost:1234/cb") && !with("https://127.0.0.1:1234/cb"));
    }

    #[test]
    fn takes_only_s256_and_its_own_address() {
        for (field, value) in [("response_type", "token"), ("code_challenge_method", "plain"), ("code_challenge", "short"), ("resource", "https://other.example/mcp")] {
            assert!(asked(&link(&[(field, value)]), ORIGIN).is_err(), "{field}");
        }
        let good = asked(&link(&[("resource", &resource(ORIGIN))]), ORIGIN).unwrap();
        assert_eq!(good.back(ORIGIN, "code", "c1"), "https://grok.com/callback?via=mcp&code=c1&iss=https%3A%2F%2Fstudio.tail1234.ts.net%3A10000&state=a+b%26c");
    }

    #[test]
    fn a_copied_client_id_that_goes_elsewhere_is_another_app() {
        let real = client(&["https://grok.com/callback"]);
        let copy = App { redirects: vec!["https://evil.com/callback".into()], ..App::from_client_id(&real).unwrap() }.client_id();
        assert!(App::from_client_id(&copy).is_some() && app_id(&copy) != app_id(&real) && app_id(&real) == app_id(&real));
    }

    #[test]
    fn the_page_shows_the_app_as_text() {
        let body = json!({ "client_name": "<img src=x onerror=alert(1)>\"'", "redirect_uris": ["https://grok.com/callback"] });
        let id = register(body.to_string().as_bytes()).unwrap()["client_id"].as_str().unwrap().to_string();
        let asked = asked(&link(&[("client_id", &id), ("redirect_uri", "https://grok.com/callback"), ("state", "\"><script>")]), ORIGIN).unwrap();
        let html = approval_page(&asked, ORIGIN, Some("<b>no</b>"));
        assert!(!html.contains("<img") && !html.contains("<script") && !html.contains("<b>"), "{html}");
        assert!(html.contains("grok.com") && html.contains("studio.tail1234.ts.net:10000"));
    }

    #[test]
    fn reads_forms() {
        let form = fields("a=1+2&b=%26%3D&c=x&c=y&d=1#2");
        assert_eq!((form.get("a").map(String::as_str), form.get("b").map(String::as_str), form.get("c"), form.get("d").map(String::as_str)), (Some("1 2"), Some("&="), None, Some("1#2")));
    }
}
