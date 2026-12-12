//! Personal, read-only brief. Save each result before moving to the next source.
use crate::db::{now_ms, Db};
use crate::{connectors, mac_apps, AppState};
use chrono::{DateTime, Days, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

const KEY: &str = "daily_briefs";
const CHANGED: &str = "daily_changed";
const KEEP: usize = 14;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Grimoire,
    Calendar,
    Reminders,
    Mail,
    Gmail,
    Slack,
    Github,
    Linear,
    Clickup,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    sources: Vec<Source>,
    time: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { sources: vec![Source::Grimoire], time: None }
    }
}

#[derive(Clone, Deserialize, Serialize, Debug, PartialEq)]
pub struct Item {
    pub title: String,
    pub detail: String,
    pub url: Option<String>,
    #[serde(default, rename = "endsAt", skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<i64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Section {
    source: Source,
    checked_at: Option<i64>,
    items: Vec<Item>,
    error: Option<String>,
}

impl Section {
    fn finished(&self) -> bool {
        self.checked_at.is_some() && self.error.is_none()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Brief {
    id: String,
    started_at: i64,
    scheduled: bool,
    sections: Vec<Section>,
}

#[derive(Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    preferences: Preferences,
    briefs: Vec<Brief>,
    last_scheduled: Option<String>,
    #[serde(skip_deserializing)]
    active: Option<String>,
}

// Active work belongs to this process. On restart unfinished sections remain available for retry.
#[derive(Default)]
pub struct Daily(Mutex<Journal>);

fn clock(value: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(value, "%H:%M").map_err(|_| "Choose a daily time between 00:00 and 23:59.".into())
}

impl Journal {
    fn configure(&mut self, preferences: Preferences, now: DateTime<Local>) -> Result<(), String> {
        if self.active.is_some() {
            return Err("Wait for the current brief to finish.".into());
        }
        if preferences.sources.is_empty() || preferences.sources.iter().enumerate().any(|(i, s)| preferences.sources[..i].contains(s)) {
            return Err("Choose at least one source and select each source only once.".into());
        }
        if let Some(time) = &preferences.time {
            if clock(time)? <= now.time() && preferences.time != self.preferences.time {
                self.last_scheduled = Some(now.date_naive().to_string());
            }
        }
        self.preferences = preferences;
        Ok(())
    }

    fn due(&self, now: DateTime<Local>) -> bool {
        self.active.is_none()
            && self.preferences.time.as_deref().is_some_and(|v| clock(v).is_ok_and(|t| t <= now.time()))
            && self.last_scheduled.as_ref().is_none_or(|date| date < &now.date_naive().to_string())
    }

    fn begin(&mut self, retry: Option<&str>, scheduled: bool, now: DateTime<Local>) -> Result<Brief, String> {
        if self.active.is_some() {
            return Err("A brief is already running.".into());
        }
        let today = now.date_naive();
        let brief = if let Some(id) = retry {
            let brief = self.briefs.iter_mut().find(|b| b.id == id).ok_or("This brief is no longer available.")?;
            if Local.timestamp_millis_opt(brief.started_at).single().is_none_or(|start| start.date_naive() != today) {
                return Err("Start a new brief for today.".into());
            }
            if brief.sections.iter().all(Section::finished) {
                return Err("All sources have already been checked.".into());
            }
            for section in &mut brief.sections {
                if !section.finished() {
                    if !self.preferences.sources.contains(&section.source) {
                        return Err("A source has been turned off. Start a new brief or re-enable the source.".into());
                    }
                    section.checked_at = None;
                    section.error = None;
                }
            }
            brief.clone()
        } else {
            let sections = self
                .preferences
                .sources
                .iter()
                .map(|source| Section { source: *source, checked_at: None, items: vec![], error: None })
                .collect();
            let brief = Brief { id: uuid::Uuid::new_v4().to_string(), started_at: now.timestamp_millis(), scheduled, sections };
            if scheduled {
                self.last_scheduled = Some(today.to_string());
            }
            self.briefs.insert(0, brief.clone());
            self.briefs.truncate(KEEP);
            brief
        };
        self.active = Some(brief.id.clone());
        Ok(brief)
    }

    fn record(&mut self, id: &str, source: Source, result: Result<Vec<Item>, String>) -> Result<(), String> {
        let brief = self.briefs.iter_mut().find(|b| b.id == id).ok_or("Brief no longer available.")?;
        let section = brief.sections.iter_mut().find(|s| s.source == source && s.checked_at.is_none()).ok_or("Source already checked.")?;
        match result {
            Ok(items) => section.items = items,
            Err(message) => section.error = Some(message),
        }
        section.checked_at = Some(now_ms());
        if brief.sections.iter().all(|s| s.checked_at.is_some()) {
            self.active = None;
        }
        Ok(())
    }
}

impl Daily {
    fn change<T>(&self, db: &Db, f: impl FnOnce(&mut Journal) -> Result<T, String>) -> Result<T, String> {
        let mut state = self.0.lock().map_err(|_| "Brief history is unavailable.")?;
        let mut updated = state.clone();
        let output = f(&mut updated)?;
        db.set_setting(KEY, &serde_json::to_string(&updated).map_err(|e| e.to_string())?)?;
        *state = updated;
        Ok(output)
    }
}

fn start(app: &AppHandle, retry: Option<String>, scheduled: bool) -> Result<String, String> {
    let state = app.state::<AppState>();
    let daily = app.try_state::<Daily>().ok_or("Brief history is unavailable.")?;
    let brief = daily.change(&state.db, |j| {
        let now = Local::now();
        if scheduled && !j.due(now) {
            return Err("No brief due.".into());
        }
        j.begin(retry.as_deref(), scheduled, now)
    })?;
    let _ = app.emit(CHANGED, ());
    let id = brief.id.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let daily = app.state::<Daily>();
        for section in brief.sections.iter().filter(|s| !s.finished()) {
            let result = tokio::time::timeout(Duration::from_secs(45), read(&state, section.source, brief.started_at))
                .await
                .unwrap_or_else(|_| Err("The source took too long to respond. Try again.".into()));
            if let Err(error) = daily.change(&state.db, |j| j.record(&brief.id, section.source, result)) {
                if let Ok(mut journal) = daily.0.lock() {
                    journal.active = None;
                }
                eprintln!("Could not save a daily brief: {error}");
                let _ = app.emit(CHANGED, ());
                break;
            }
            let _ = app.emit(CHANGED, ());
        }
    });
    Ok(id)
}

fn saved(db: &Db) -> Result<Option<Journal>, String> {
    db.setting(KEY)?.map(|s| serde_json::from_str(&s).map_err(|e| e.to_string())).transpose()
}

// A phone can read the latest snapshot for this Mac's day, never refresh accounts or fetch history.
pub(crate) fn phone_brief(db: &Db, now: DateTime<Local>) -> Result<serde_json::Value, String> {
    let journal = saved(db).map_err(|_| "Could not read the daily brief on this Mac.")?.unwrap_or_default();
    let Some(mut brief) = journal.briefs.into_iter().next() else { return Ok(serde_json::Value::Null) };
    if Local.timestamp_millis_opt(brief.started_at).single().is_none_or(|start| start.date_naive() != now.date_naive()) {
        return Ok(serde_json::Value::Null);
    }
    brief.sections.retain(|s| journal.preferences.sources.contains(&s.source));
    for section in &mut brief.sections {
        if section.error.is_some() {
            section.error = Some("Check this source on your Mac.".into());
        }
        for item in &mut section.items {
            item.url = None;
        }
    }
    Ok(serde_json::json!(brief))
}

pub fn install(app: &AppHandle) {
    let db = &app.state::<AppState>().db;
    let journal = match saved(db) {
        Ok(value) => value.unwrap_or_default(),
        Err(e) => {
            eprintln!("Could not read daily brief history: {e}");
            return;
        }
    };
    app.manage(Daily(Mutex::new(journal)));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let due = app.state::<Daily>().0.lock().is_ok_and(|j| j.due(Local::now()));
            if due {
                if let Err(e) = start(&app, None, true) {
                    eprintln!("Could not start today's brief: {e}");
                }
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

#[tauri::command]
pub fn daily_briefs(daily: State<Daily>) -> Result<Journal, String> {
    daily.0.lock().map(|j| j.clone()).map_err(|_| "Brief history is unavailable.".into())
}

#[tauri::command]
pub fn configure_brief(app: AppHandle, state: State<AppState>, daily: State<Daily>, preferences: Preferences) -> Result<(), String> {
    daily.change(&state.db, |j| j.configure(preferences, Local::now()))?;
    let _ = app.emit(CHANGED, ());
    Ok(())
}

#[tauri::command]
pub fn prepare_day(app: AppHandle, retry: Option<String>) -> Result<String, String> {
    start(&app, retry, false)
}

#[tauri::command]
pub fn delete_brief(app: AppHandle, state: State<AppState>, daily: State<Daily>, id: String) -> Result<(), String> {
    daily.change(&state.db, |j| {
        if j.active.as_ref() == Some(&id) {
            return Err("Wait for the brief to finish before deleting it.".into());
        }
        j.briefs.retain(|brief| brief.id != id);
        Ok(())
    })?;
    let _ = app.emit(CHANGED, ());
    Ok(())
}

fn clipped(value: &str) -> String {
    let mut chars = value.trim().chars();
    let mut text: String = chars.by_ref().take(200).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

fn item(title: &str, detail: &str) -> Item {
    Item { title: clipped(title), detail: clipped(detail), url: None, ends_at: None }
}

fn time(seconds: i64, format: &str) -> String {
    Local.timestamp_opt(seconds, 0).single().map(|v| v.format(format).to_string()).unwrap_or_default()
}

fn mac_read(source: Source, from: i64, until: i64) -> Result<Vec<Item>, String> {
    let mac = mac_apps::system();
    match source {
        Source::Calendar => {
            let mut events = mac.events(from, until, None)?;
            events.sort_by_key(|e| e.start);
            Ok(events
                .into_iter()
                .filter(|e| e.end > from && e.start < until)
                .take(8)
                .map(|e| {
                    let when = if e.all_day { "All day".into() } else { time(e.start, "%H:%M") };
                    Item { ends_at: Some(e.end * 1000), ..item(&e.title, &format!("{when} · {}", e.calendar)) }
                })
                .collect())
        }
        Source::Reminders => {
            let mut reminders = mac.reminders(None, false)?;
            reminders.sort_by_key(|r| r.due);
            Ok(reminders
                .into_iter()
                .filter_map(|r| {
                    let (due, timed) = r.due?;
                    let when = time(due, if timed { "%b %-d, %H:%M" } else { "%b %-d" });
                    (!r.completed && due < until).then(|| item(&r.title, &format!("{when} · {}", r.list)))
                })
                .take(8)
                .collect())
        }
        Source::Mail => {
            let query =
                mac_apps::MailQuery { account: None, mailbox: None, query: None, since: from - 86_400, until: Some(from + 1), limit: 8 };
            Ok(mac
                .mail_search(&query)?
                .messages
                .into_iter()
                .map(|m| {
                    let when = time(m.date, "%H:%M");
                    let title = if m.subject.trim().is_empty() { "(No subject)" } else { &m.subject };
                    item(title, &format!("{when} · {}{}", if m.read { "" } else { "Unread · " }, m.from))
                })
                .collect())
        }
        _ => Err("Choose a Mac app.".into()),
    }
}

pub(crate) fn web_link(raw: &str, domain: &str) -> Option<String> {
    let url = tauri::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && (host == domain || host.ends_with(&format!(".{domain}")))
        && raw.len() <= 1500)
        .then(|| url.to_string())
}

fn connector_items(reply: &serde_json::Value, key: &str, domain: &str) -> Result<Vec<Item>, String> {
    let invalid = "The service didn't return a readable list. Check its connection and try again.";
    let content = if let Some(data) = reply.get("structuredContent").filter(|data| !data.is_null()) {
        data.clone()
    } else {
        let text = reply["content"][0]["text"].as_str().ok_or(invalid)?;
        serde_json::from_str(text).map_err(|_| invalid)?
    };
    let data = content.get("data").unwrap_or(&content);
    let rows = data.get(key).or_else(|| data.get("results")).unwrap_or(data).as_array().ok_or(invalid)?;
    let mut items = Vec::new();
    for row in rows {
        let field = |name: &str| row[name].as_str().unwrap_or_default().trim();
        if !field("completedAt").is_empty() || !field("canceledAt").is_empty() {
            continue;
        }
        let title = if field("title").is_empty() { field("name") } else { field("title") };
        if title.is_empty() {
            return Err(invalid.into());
        }
        let status = row["status"]["status"].as_str().unwrap_or_else(|| field("status"));
        let reference = row["number"].as_u64().map(|n| format!("#{n}")).unwrap_or_else(|| field("identifier").to_string());
        let detail = [reference.as_str(), status, field("dueDate")].into_iter().filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" · ");
        let mut result = item(title, &detail);
        result.url = web_link(field("html_url"), domain).or_else(|| web_link(field("url"), domain));
        items.push(result);
        if items.len() == 8 {
            break;
        }
    }
    Ok(items)
}

async fn read(state: &AppState, source: Source, started: i64) -> Result<Vec<Item>, String> {
    let from = Local.timestamp_millis_opt(started).single().ok_or("Invalid start time.")?;
    let tomorrow = from.date_naive().checked_add_days(Days::new(1)).ok_or("Invalid date.")?;
    let end =
        Local.from_local_datetime(&tomorrow.and_time(NaiveTime::MIN)).earliest().ok_or("Unable to find midnight in this time zone.")?;
    match source {
        Source::Grimoire => {
            let mut items = Vec::new();
            let approvals = state.approvals.waiting().len();
            let questions = crate::inbox::open_questions(&state.db)?.len();
            let drafts = crate::drafts::list(&state.db)?.iter().filter(|d| d.state == crate::drafts::DraftState::Draft).count();
            if approvals + questions + drafts > 0 {
                items.push(item("Waiting in Inbox", &format!("Approvals · {approvals}     Questions · {questions}     Drafts · {drafts}")));
            }
            let mut routines = state.db.list_routines()?;
            routines.sort_by_key(|r| r.next_run_at);
            for routine in routines.into_iter().filter(|r| r.enabled) {
                if let Some(at) = routine.next_run_at.filter(|at| *at >= started && *at < end.timestamp_millis()) {
                    items.push(item(&routine.name, &format!("Ritual · {}", time(at / 1000, "%H:%M"))));
                    if items.len() == 8 {
                        break;
                    }
                }
            }
            Ok(items)
        }
        Source::Calendar | Source::Mail | Source::Reminders => {
            tokio::task::spawn_blocking(move || mac_read(source, from.timestamp(), end.timestamp()))
                .await
                .map_err(|_| "The Mac app stopped responding.")?
        }
        Source::Gmail | Source::Slack => {
            let service = if source == Source::Gmail { "gmail" } else { "slack" };
            crate::mailbox::read(&state.db, state.secrets.as_ref(), service).await
        }
        Source::Github | Source::Linear | Source::Clickup => {
            let (service, key, domain) = match source {
                Source::Github => ("github", "items", "github.com"),
                Source::Linear => ("linear", "issues", "linear.app"),
                _ => ("clickup", "tasks", "clickup.com"),
            };
            let result = connectors::daily_read(&state.db, state.secrets.as_ref(), service).await?;
            connector_items(&result, key, domain)
        }
    }
}

#[tauri::command]
pub async fn open_daily_app(source: Source) -> Result<(), String> {
    let id = match source {
        Source::Calendar => "com.apple.iCal",
        Source::Mail => "com.apple.mail",
        Source::Reminders => "com.apple.reminders",
        _ => return Err("Choose a Mac app.".into()),
    };
    let status = tokio::process::Command::new("/usr/bin/open").args(["-b", id]).status().await.map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Couldn't open the Mac app.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn today(hour: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 4, 20, hour, 0, 0).single().unwrap()
    }

    #[test]
    fn phone_snapshot_excludes_old_days_disabled_sources_urls_and_error_details() {
        let db = Db::open_in_memory().unwrap();
        assert!(phone_brief(&db, today(7)).unwrap().is_null());
        let mut j = Journal::default();
        j.preferences.sources = vec![Source::Calendar, Source::Slack, Source::Gmail];
        let brief = j.begin(None, false, today(8)).unwrap();
        j.record(&brief.id, Source::Calendar, Ok(vec![Item {
            title: "Standup".into(), detail: "9 AM".into(), url: Some("private".into()), ends_at: None,
        }])).unwrap();
        j.record(&brief.id, Source::Slack, Err("private".into())).unwrap();
        j.record(&brief.id, Source::Gmail, Ok(vec![])).unwrap();
        j.preferences.sources.pop();
        db.set_setting(KEY, &serde_json::to_string(&j).unwrap()).unwrap();
        let snapshot = phone_brief(&db, today(9)).unwrap();
        assert_eq!(snapshot["sections"].as_array().unwrap().len(), 2);
        assert!(snapshot.to_string().contains("Standup"));
        assert!(!snapshot.to_string().contains("private"));
        assert!(phone_brief(&db, today(9) + Days::new(1)).unwrap().is_null());
    }

    #[test]
    fn optional_daily_schedule_runs_once_after_local_time_even_on_restart() {
        let mut journal = Journal::default();
        assert!(!journal.due(today(9)));
        let preferences = Preferences { sources: vec![Source::Calendar], time: Some("09:00".into()) };
        journal.configure(preferences.clone(), today(8)).unwrap();
        assert!(!journal.due(today(8)));
        assert!(journal.due(today(9)));
        journal.begin(None, true, today(9)).unwrap();
        let restarted: Journal = serde_json::from_str(&serde_json::to_string(&journal).unwrap()).unwrap();
        assert!(restarted.active.is_none());
        assert!(!restarted.due(today(11)));
        assert!(restarted.due(today(9) + Days::new(1)));
        let mut late = Journal::default();
        late.configure(preferences, today(12)).unwrap();
        assert!(!late.due(today(12)));
    }

    #[test]
    fn retry_after_restart_preserves_successes_and_honors_removed_sources() {
        let db = Db::open_in_memory().unwrap();
        let daily = Daily::default();
        let sources = vec![Source::Calendar, Source::Mail, Source::Linear];
        let brief = daily
            .change(&db, |j| {
                j.configure(Preferences { sources, time: None }, today(8))?;
                j.begin(None, false, today(9))
            })
            .unwrap();
        assert!(daily.change(&db, |j| j.begin(None, false, today(9))).is_err());
        let result = item("Planning", "09:30");
        daily.change(&db, |j| j.record(&brief.id, Source::Calendar, Ok(vec![result.clone()]))).unwrap();
        daily.change(&db, |j| j.record(&brief.id, Source::Mail, Err("Offline".into()))).unwrap();
        let mut restored: Journal = serde_json::from_str(&db.setting(KEY).unwrap().unwrap()).unwrap();
        let retry = restored.begin(Some(&brief.id), false, today(10)).unwrap();
        assert_eq!(retry.sections[0].items, [result]);
        assert_eq!(retry.sections.iter().filter(|s| !s.finished()).map(|s| s.source).collect::<Vec<_>>(), [Source::Mail, Source::Linear]);
        assert!(restored.record(&brief.id, Source::Calendar, Ok(vec![])).is_err());
        restored.record(&brief.id, Source::Mail, Ok(vec![])).unwrap();
        restored.record(&brief.id, Source::Linear, Err("No access".into())).unwrap();
        assert!(restored.active.is_none());
        assert_eq!(restored.briefs.len(), 1);
        assert!(restored.begin(Some(&brief.id), false, today(9) + Days::new(1)).is_err());
        restored.configure(Preferences::default(), today(10)).unwrap();
        assert!(restored.begin(Some(&brief.id), false, today(10)).is_err());
    }

    #[test]
    fn parse_only_recognized_results_and_service_links() {
        let github = json!({"content":[{"type":"text","text":r#"{"items":[{"title":"Review me","number":15,"html_url":"https://github.com/a/b/pull/15"}]}"#}]});
        let list = connector_items(&github, "items", "github.com").unwrap();
        assert_eq!(list[0].detail, "#15");
        assert!(list[0].url.is_some());
        let issues = json!({"structuredContent":{"issues":[
            {"title":"One","identifier":"A-1","url":"https://linear.app.attacker.invalid/"},
            {"title":"Done","completedAt":"2026-01-01"}
        ]}});
        let list = connector_items(&issues, "issues", "linear.app").unwrap();
        assert_eq!(list, [item("One", "A-1")]);
        assert_eq!(connector_items(&json!({"structuredContent":{"data":{"tasks":[]}}}), "tasks", "clickup.com").unwrap(), []);
        assert!(connector_items(&json!({"content":[{"text":"access denied"}]}), "tasks", "clickup.com").is_err());
        assert!(web_link("file:///tmp/hi", "github.com").is_none());
    }
}
