//! WhatsApp, outbound only, two ways:
//!
//! - Click to chat: Grimoire opens a `https://wa.me/<number>?text=…` link, WhatsApp opens with the
//!   message filled in, and the person presses send from their own account. Nothing else is needed.
//!   https://faq.whatsapp.com/5913398998672934
//! - The Cloud API: Grimoire posts the message from a WhatsApp Business number the person set up in
//!   Meta's developer dashboard, with an access token they made there.
//!   https://developers.facebook.com/documentation/business-messaging/whatsapp/messages/send-messages
//!
//! Grimoire never receives WhatsApp messages. The Cloud API delivers them, and delivery failures,
//! only to a public HTTPS webhook, and Grimoire keeps this Mac private. So a Cloud API send that
//! Meta accepts can still fail later, for example outside the 24-hour window after the person last
//! wrote to the business number.

use serde_json::{json, Value};

/// Meta's Graph API. The version is pinned; Meta supports each one for about two years.
pub const GRAPH: &str = "https://graph.facebook.com/v26.0";
/// The Cloud API's limit for a text message's body.
pub const MAX_TEXT: usize = 4096;

/// A phone number in international form as digits only, for wa.me and the Cloud API's `to`.
pub fn normalize_number(number: &str) -> Result<String, String> {
    let refuse = || "Use the full international number with its country code, like +44 7700 900123.".to_string();
    let trimmed = number.trim();
    let rest = trimmed.strip_prefix('+').unwrap_or(trimmed);
    if rest.chars().any(|c| !(c.is_ascii_digit() || " -().".contains(c))) {
        return Err(refuse());
    }
    let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
    // E.164 allows up to 15 digits. A leading 0 is a local trunk or exit prefix, which wa.me refuses.
    if !(8..=15).contains(&digits.len()) || digits.starts_with('0') {
        return Err(refuse());
    }
    Ok(digits)
}

/// Shows digits as `+<digits>`.
pub fn display_number(digits: &str) -> String {
    format!("+{digits}")
}

/// Percent-encodes everything but unreserved characters, so spaces become %20 as WhatsApp's FAQ shows.
pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The click-to-chat link that opens a chat with `digits` and `text` filled in.
pub fn chat_link(digits: &str, text: &str) -> String {
    format!("https://wa.me/{digits}?text={}", encode(text))
}

/// A Cloud API phone number ID, which Meta shows under WhatsApp, API Setup.
pub fn valid_phone_number_id(id: &str) -> bool {
    (5..=30).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

/// A Meta access token. Only the characters tokens use, so nothing else reaches a header.
pub fn valid_token(token: &str) -> bool {
    (20..=2000).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.|".contains(&b))
}

pub fn phone_number_url(graph: &str, phone_number_id: &str) -> String {
    format!("{graph}/{phone_number_id}?fields=display_phone_number,verified_name")
}

pub fn messages_url(graph: &str, phone_number_id: &str) -> String {
    format!("{graph}/{phone_number_id}/messages")
}

/// A text message with link previews off.
pub fn message_body(to: &str, text: &str) -> Value {
    json!({ "messaging_product": "whatsapp", "recipient_type": "individual", "to": to, "type": "text", "text": { "preview_url": false, "body": text } })
}

/// A plain sentence for a Graph API error reply. Codes: https://developers.facebook.com/documentation/business-messaging/whatsapp/support/error-codes
pub fn error_text(reply: &Value) -> String {
    let error = &reply["error"];
    match error["code"].as_i64() {
        Some(190) => "Meta didn't accept the access token. It may have expired: temporary tokens last 24 hours. Make a new one and connect again.".into(),
        Some(131030) => "This number isn't on your test number's recipient list. Add it under WhatsApp, API Setup in Meta's dashboard, or open the message in WhatsApp instead.".into(),
        Some(131047) => "It's been more than 24 hours since this person wrote to your business number, so WhatsApp only takes an approved template. Open the message in WhatsApp instead.".into(),
        Some(130429 | 131048 | 131056) => "WhatsApp is limiting how fast this number sends. Try again later.".into(),
        Some(133010) => "Your business number isn't registered with the Cloud API yet. Finish its setup in Meta's dashboard.".into(),
        _ => format!("WhatsApp said: {}", error["message"].as_str().unwrap_or("something went wrong")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_need_a_country_code() {
        assert_eq!(normalize_number("+44 7700 900123"), Ok("447700900123".into()));
        assert_eq!(normalize_number(" +1 (555) 010-9999 "), Ok("15550109999".into()));
        assert_eq!(display_number("15550109999"), "+15550109999");
        for bad in ["07700 900123", "0044 7700 900123", "+1 555", "+1 555 010 9999 1234 5", "+1 555 010 abc", "+1 555 010 9999?text=hi", ""] {
            assert!(normalize_number(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn chat_links_carry_the_text_encoded() {
        assert_eq!(chat_link("15550109999", "Hi Mom, it's 5 & 6?"), "https://wa.me/15550109999?text=Hi%20Mom%2C%20it%27s%205%20%26%206%3F");
        assert_eq!(chat_link("15550109999", "line\nbreak é"), "https://wa.me/15550109999?text=line%0Abreak%20%C3%A9");
    }

    #[test]
    fn ids_and_tokens_are_checked_before_any_request() {
        assert!(valid_phone_number_id("106540352242922"));
        assert!(!valid_phone_number_id("106540352242922/messages"));
        assert!(valid_token("EAAGm0PX4ZCpsBA1234567890abcdefZZZ"));
        assert!(!valid_token("EAAGm0PX4ZCpsBA1234567890\r\nX-Evil: 1"));
        assert!(!valid_token("short"));
    }

    #[test]
    fn errors_read_plainly() {
        assert!(error_text(&json!({ "error": { "code": 131047, "message": "Re-engagement message" } })).contains("24 hours"));
        assert!(error_text(&json!({ "error": { "code": 190 } })).contains("access token"));
        assert_eq!(error_text(&json!({ "error": { "code": 100, "message": "Invalid parameter" } })), "WhatsApp said: Invalid parameter");
        assert_eq!(message_body("15550109999", "hi")["text"], json!({ "preview_url": false, "body": "hi" }));
    }
}
