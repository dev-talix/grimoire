//! Voice calls from a paired phone. What's said on a call stays out of the chat: its rows have roles of
//! their own, which the chat, search, previews and titles leave out. The familiar still has them as part
//! of the conversation. What it marks for the chat becomes a normal message, and so does a reply nobody
//! got to hear.

use std::time::Duration;

use rusqlite::{params, OptionalExtension};

use crate::db::{Db, Message, Provider};

/// What the person said on a call.
pub const HEARD: &str = "heard";
/// What the familiar said on a call. Its source is the id of the message it answers, since a second call
/// can add its own message before the first one gets its reply.
pub const SPOKEN: &str = "spoken";
/// How long the phone has to say it got a finished reply before the reply goes in the chat.
pub const UNHEARD: Duration = Duration::from_secs(10);

/// Goes before each thing said on a call.
pub const NOTE: &str = "(Grimoire: the person said this on a voice call. Your reply is read aloud and stays out of the chat, \
so answer the way you'd speak: a few short sentences, no Markdown, links or code, and don't narrate your steps. \
If the call has an outcome worth keeping, such as a result, a list, a link, a number or a decision, end your reply with \
a line that says only [post], then what should show in the chat. Most replies don't need it. Never post small talk or a \
recap of the call.)";

const POST: &str = "[post]";
/// Said when a reply only has something for the chat.
const POSTED: &str = "I put it in the chat.";

/// The part of a reply to say, and the part for the chat, which may be empty.
pub fn split(text: &str) -> (&str, &str) {
    let Some(at) = text.to_ascii_lowercase().find(POST) else { return (text, "") };
    let (spoken, post) = (text[..at].trim(), text[at + POST.len()..].trim());
    (if spoken.is_empty() && !post.is_empty() { POSTED } else { spoken }, post)
}

/// The reasoning effort for a call turn. Codex keeps the last effort sent on a thread, so lower it
/// only when the familiar has its own effort set (which the next normal turn restores).
pub fn effort(provider: &Provider, current: Option<&str>) -> Option<String> {
    if *provider != Provider::Codex {
        return current.map(str::to_string);
    }
    match current.filter(|e| !e.is_empty()) {
        None => None,
        Some(e) if matches!(e, "none" | "minimal" | "low") => Some(e.to_string()),
        Some(_) => Some("low".into()),
    }
}

fn effort_key(session: &str) -> String {
    format!("call_effort:{session}")
}

/// Keeps the effort a call lowered in `session`, for its next normal turn.
pub fn keep_effort(db: &Db, session: &str, effort: &str) {
    let _ = db.set_setting(&effort_key(session), effort);
}

/// Takes back the effort `session` had before a call. Only a familiar whose own effort was cleared since needs it.
pub fn take_effort(db: &Db, session: &str) -> Option<String> {
    db.with(|c| c.query_row("DELETE FROM settings WHERE key = ?1 RETURNING value", [effort_key(session)], |r| r.get(0)).optional()).ok().flatten()
}

/// Puts what the person said in message `id`, and the replies to it, in the chat as normal messages.
pub fn show(db: &Db, id: i64) -> Result<Vec<Message>, String> {
    let ids: Vec<i64> = db.with(|c| {
        let tx = c.unchecked_transaction()?;
        let ids = tx
            .prepare_cached(
                "SELECT m.id FROM messages m JOIN messages p ON p.id = ?1 AND p.role = ?2
                 WHERE m.id = ?1 OR (m.id > ?1 AND m.agent_id = p.agent_id AND m.role = ?3 AND m.source = CAST(?1 AS TEXT))
                 ORDER BY m.id",
            )?
            .query_map(params![id, HEARD, SPOKEN], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        for row in &ids {
            tx.execute("UPDATE messages SET role = iif(role = ?2, 'user', 'assistant'), source = iif(role = ?2, source, NULL) WHERE id = ?1", params![row, HEARD])?;
            // The search index only follows new messages and changed text.
            tx.execute("INSERT INTO messages_fts(rowid, text) SELECT id, text FROM messages WHERE id = ?1", [row])?;
        }
        tx.commit()?;
        Ok(ids)
    })?;
    ids.into_iter().filter_map(|id| db.message(id).transpose()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_what_to_say_from_what_to_post() {
        assert_eq!(split("It's at nine."), ("It's at nine.", ""));
        assert_eq!(split("Three things to buy.\n\n[post]\n- Milk\n- Eggs"), ("Three things to buy.", "- Milk\n- Eggs"));
        assert_eq!(split("İt's done. [Post] https://example.com"), ("İt's done.", "https://example.com"));
        assert_eq!(split("[post]\nThe plan"), (POSTED, "The plan"));
        assert_eq!(split("All set.\n[post]\n"), ("All set.", ""));
    }

    #[test]
    fn lowers_only_explicit_codex_effort_on_calls() {
        assert_eq!(effort(&Provider::Codex, None), None);
        assert_eq!(effort(&Provider::Codex, Some("")), None);
        for kept in ["none", "minimal", "low"] {
            assert_eq!(effort(&Provider::Codex, Some(kept)).as_deref(), Some(kept));
        }
        for lowered in ["medium", "high", "xhigh", "persistent"] {
            assert_eq!(effort(&Provider::Codex, Some(lowered)).as_deref(), Some("low"));
        }
        assert_eq!(effort(&Provider::Claude, Some("high")).as_deref(), Some("high"));
        assert_eq!(effort(&Provider::Claude, None), None);
    }

    #[test]
    fn gives_back_the_effort_a_call_lowered_once() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(take_effort(&db, "s1"), None);
        keep_effort(&db, "s1", "high");
        assert_eq!(take_effort(&db, "s2"), None);
        assert_eq!(take_effort(&db, "s1").as_deref(), Some("high"));
        assert_eq!(take_effort(&db, "s1"), None);
    }
}
