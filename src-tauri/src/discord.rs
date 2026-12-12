//! Discord, outbound only, through an incoming webhook the person makes in their own server
//! (Server Settings, Integrations, Webhooks). A webhook posts to one channel and needs no bot, no
//! developer app, and no listener on this Mac. Reading Discord would need a bot on the Gateway, which
//! Grimoire doesn't run.
//!
//! The webhook URL is a credential: its last part is the token. Grimoire keeps only the id in its
//! database and the token in the Keychain, and rebuilds the URL from `API` itself, so a pasted URL
//! never decides where a request goes.

use serde_json::{json, Value};
use tauri::Url;

/// Discord's API, version 10. Execute Webhook and Get Webhook with Token:
/// https://docs.discord.com/developers/resources/webhook
pub const API: &str = "https://discord.com/api/v10";
/// Discord's limit for a message's content.
pub const MAX_TEXT: usize = 2000;
const HOSTS: [&str; 4] = ["discord.com", "discordapp.com", "canary.discord.com", "ptb.discord.com"];

#[derive(Debug, Clone, PartialEq)]
pub struct Webhook {
    pub id: String,
    pub token: String,
}

/// A webhook URL as Discord shows it under Copy Webhook URL, like
/// `https://discord.com/api/webhooks/123/abc`. Anything else is refused.
pub fn parse_webhook(url: &str) -> Result<Webhook, String> {
    let refuse = || "That isn't a Discord webhook URL. In Discord, open the channel's settings, then Integrations, Webhooks, and Copy Webhook URL.".to_string();
    let url = Url::parse(url.trim()).map_err(|_| refuse())?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https" || !HOSTS.contains(&host) || url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err(refuse());
    }
    let parts: Vec<&str> = url.path_segments().ok_or_else(refuse)?.filter(|p| !p.is_empty()).collect();
    let rest = match parts.as_slice() {
        ["api", "webhooks", rest @ ..] => rest,
        ["api", version, "webhooks", rest @ ..] if version.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => rest,
        _ => return Err(refuse()),
    };
    let [id, token] = rest else { return Err(refuse()) };
    let id_ok = (15..=21).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    let token_ok = (20..=200).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !id_ok || !token_ok {
        return Err(refuse());
    }
    Ok(Webhook { id: id.to_string(), token: token.to_string() })
}

pub fn webhook_url(api: &str, webhook: &Webhook) -> String {
    format!("{api}/webhooks/{}/{}", webhook.id, webhook.token)
}

/// The body for Execute Webhook. No mention pings anyone, @everyone included.
pub fn message_body(text: &str) -> Value {
    json!({ "content": text, "allowed_mentions": { "parse": [] } })
}

/// Checks Get Webhook with Token's reply and gives the webhook's name. Only an incoming webhook
/// (type 1) can post.
pub fn webhook_name(webhook: &Webhook, reply: &Value) -> Result<String, String> {
    if reply["id"].as_str() != Some(&webhook.id) || reply["type"].as_i64() != Some(1) {
        return Err("Discord says that isn't an incoming webhook. Make one under the channel's Integrations, Webhooks.".into());
    }
    Ok(reply["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Webhook").to_string())
}

/// A plain sentence for a Discord error reply.
pub fn error_text(status: u16, reply: &Value) -> String {
    match status {
        401 | 403 | 404 => "Discord doesn't accept this webhook anymore. Someone may have deleted it. Remove it here and add a new one.".into(),
        429 => match reply["retry_after"].as_f64() {
            Some(wait) => format!("Discord is limiting how fast this webhook posts. Try again in {} seconds.", wait.ceil().max(1.0)),
            None => "Discord is limiting how fast this webhook posts. Try again shortly.".into(),
        },
        _ => format!("Discord said: {}", reply["message"].as_str().unwrap_or("something went wrong")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_-abcDEF123_";

    #[test]
    fn accepts_only_discord_webhook_urls() {
        let good = Webhook { id: "123456789012345678".into(), token: TOKEN.into() };
        for url in [
            format!("https://discord.com/api/webhooks/123456789012345678/{TOKEN}"),
            format!(" https://discordapp.com/api/webhooks/123456789012345678/{TOKEN}/ "),
            format!("https://canary.discord.com/api/v10/webhooks/123456789012345678/{TOKEN}?thread_id=1"),
        ] {
            assert_eq!(parse_webhook(&url), Ok(good.clone()), "{url}");
        }
        for bad in [
            format!("http://discord.com/api/webhooks/123456789012345678/{TOKEN}"),
            format!("https://discord.com.evil.example/api/webhooks/123456789012345678/{TOKEN}"),
            format!("https://evil.example/api/webhooks/123456789012345678/{TOKEN}"),
            format!("https://discord.com:8443/api/webhooks/123456789012345678/{TOKEN}"),
            format!("https://me:pw@discord.com/api/webhooks/123456789012345678/{TOKEN}"),
            format!("https://discord.com/api/webhooks/123456789012345678/{TOKEN}/slack"),
            format!("https://discord.com/api/webhooks/12ab/{TOKEN}"),
            "https://discord.com/api/webhooks/123456789012345678/short".to_string(),
            format!("https://discord.com/api/webhooks/123456789012345678/{TOKEN}%0A"),
            "https://discord.com/channels/1/2".to_string(),
            "not a url".to_string(),
        ] {
            assert!(parse_webhook(&bad).is_err(), "{bad} should be refused");
        }
        assert_eq!(webhook_url("https://discord.com/api/v10", &good), format!("https://discord.com/api/v10/webhooks/123456789012345678/{TOKEN}"));
    }

    #[test]
    fn mentions_never_ping_and_only_incoming_webhooks_count() {
        assert_eq!(message_body("@everyone hi")["allowed_mentions"], json!({ "parse": [] }));
        let hook = Webhook { id: "123456789012345678".into(), token: TOKEN.into() };
        assert_eq!(webhook_name(&hook, &json!({ "id": "123456789012345678", "type": 1, "name": " Captain Hook " })), Ok("Captain Hook".into()));
        assert!(webhook_name(&hook, &json!({ "id": "123456789012345678", "type": 2, "name": "Follower" })).is_err());
        assert!(webhook_name(&hook, &json!({ "id": "999", "type": 1 })).is_err());
        assert!(error_text(429, &json!({ "retry_after": 2.4 })).contains("3 seconds"));
        assert!(error_text(404, &json!({})).contains("Remove it here"));
        assert_eq!(error_text(400, &json!({ "message": "Cannot send an empty message" })), "Discord said: Cannot send an empty message");
    }
}
