//! Collections: familiar templates to browse, install, share as a file, and import.
//!
//! One shape, `FamiliarTemplate`, covers the templates bundled with Grimoire, the ones a familiar
//! proposes from a chat with `propose_familiar`, and `.familiar.json` files people pass around.
//! Nothing becomes a familiar until the person reviews it and presses Create. Installing goes through
//! the same planner as any import, so names, skills, and rituals get the same checks, and rituals
//! always come in turned off. Files never carry memory facts, chat, workspaces, grants, or tokens,
//! and anything that looks like a secret blocks sharing.

use crate::db::{now_ms, Access, Agent, Avatar, Db, Provider, Schedule};
use crate::marketplace::{Draft, DraftRitual};
use crate::memory::{self, Entry, Owner, Scope};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

pub const CHANGED: &str = "collections_changed";
pub const TOOL_NAMES: [&str; 1] = ["propose_familiar"];

const FILE_KIND: &str = "grimoire-familiar";
const FILE_VERSION: u32 = 1;
const MAX_FILE: u64 = 1024 * 1024;
const MAX_INSTRUCTIONS: usize = 40;
const MAX_SKILLS: usize = 12;
const MAX_SKILL_BODY: usize = 20_000;
const MAX_RITUALS: usize = 6;
const MAX_PROMPT: usize = 4_000;
const MAX_CONNECTORS: usize = 8;
const MAX_EXAMPLES: usize = 8;
const MAX_EXAMPLE: usize = 300;
const MAX_SUMMARY: usize = 300;
const MAX_TAGS: usize = 8;
/// Pending proposals one familiar can leave, so a looping chat can't fill the list.
const MAX_PROPOSALS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FamiliarTemplate {
    /// A bundled template's id, like inbox-triage. Empty for proposals and files.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub avatar: Option<Avatar>,
    /// What the familiar is told at the start of every chat. Each line becomes a memory rule.
    #[serde(default)]
    pub instructions: Vec<String>,
    #[serde(default)]
    pub skills: Vec<TemplateSkill>,
    #[serde(default)]
    pub rituals: Vec<TemplateRitual>,
    /// Connector catalog ids, like linear. Suggestions only: the person ticks the ones to add.
    #[serde(default)]
    pub connectors: Vec<String>,
    /// Prompts to try once the familiar exists.
    #[serde(default)]
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TemplateSkill {
    pub name: String,
    pub description: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TemplateRitual {
    pub name: String,
    pub prompt: String,
    pub schedule: Schedule,
}

/// Something in a template the person should look at. A secret blocks sharing and proposals.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    pub secret: bool,
    pub text: String,
}

// ---- Tables ----

/// Creates this feature's tables. Safe to run on every start.
pub fn init(db: &Db) -> Result<(), String> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS familiar_proposals (
               id TEXT PRIMARY KEY,
               agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
               template TEXT NOT NULL,
               created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS familiar_installs (
               agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
               template_id TEXT NOT NULL DEFAULT '',
               origin TEXT NOT NULL,
               examples TEXT NOT NULL DEFAULT '[]',
               installed_at INTEGER NOT NULL
             );",
        )
    })
}

// ---- Bundled templates ----

pub fn bundled() -> &'static [FamiliarTemplate] {
    static LIST: OnceLock<Vec<FamiliarTemplate>> = OnceLock::new();
    LIST.get_or_init(|| serde_json::from_str(include_str!("collections/templates.json")).unwrap_or_default())
}

// ---- Checks ----

fn too_long(text: &str, max: usize) -> bool {
    text.chars().count() > max
}

/// Trimmed, non-empty lines.
fn lines(list: Vec<String>) -> Vec<String> {
    list.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Checks a template from anywhere: the window, a file, or a familiar. Trims text, drops empty lines,
/// and leaves out connectors and avatars Grimoire doesn't know, each with a note. Anything else wrong
/// is an error.
pub fn clean(t: FamiliarTemplate) -> Result<(FamiliarTemplate, Vec<String>), String> {
    let mut notes = Vec::new();
    let name = crate::clean_name(&t.name)?;
    let summary = t.summary.trim().to_string();
    if too_long(&summary, MAX_SUMMARY) {
        return Err(format!("Keep the summary to {MAX_SUMMARY} characters."));
    }
    let category = t.category.trim().chars().take(40).collect();
    let tags: Vec<String> = lines(t.tags).into_iter().map(|s| s.chars().take(30).collect()).take(MAX_TAGS).collect();
    let avatar = match t.avatar {
        Some(a) if a.validate().is_err() => {
            notes.push("Its avatar isn't one Grimoire can draw, so it gets a new one.".into());
            None
        }
        other => other,
    };

    let instructions = lines(t.instructions);
    if instructions.len() > MAX_INSTRUCTIONS {
        return Err(format!("A template can have up to {MAX_INSTRUCTIONS} instructions; this one has {}.", instructions.len()));
    }
    if let Some((i, _)) = instructions.iter().enumerate().find(|(_, s)| too_long(s, memory::ENTRY_LIMIT)) {
        return Err(format!("Instruction {} is over {} characters. Split it in two.", i + 1, memory::ENTRY_LIMIT));
    }

    if t.skills.len() > MAX_SKILLS {
        return Err(format!("A template can have up to {MAX_SKILLS} skills."));
    }
    let mut skills: Vec<TemplateSkill> = Vec::new();
    for s in t.skills {
        let skill = TemplateSkill {
            name: s.name.trim().to_string(),
            description: s.description.split_whitespace().collect::<Vec<_>>().join(" "),
            body: s.body.trim().to_string(),
        };
        crate::skills::check_name(&skill.name)?;
        if skills.iter().any(|other| other.name == skill.name) {
            return Err(format!("Two skills are named {}.", skill.name));
        }
        if skill.description.is_empty() || too_long(&skill.description, 1024) {
            return Err(format!("The skill {} needs a description of 1 to 1024 characters.", skill.name));
        }
        if skill.body.is_empty() || too_long(&skill.body, MAX_SKILL_BODY) {
            return Err(format!("The skill {} needs instructions of up to {MAX_SKILL_BODY} characters.", skill.name));
        }
        skills.push(skill);
    }

    if t.rituals.len() > MAX_RITUALS {
        return Err(format!("A template can have up to {MAX_RITUALS} rituals."));
    }
    let mut rituals = Vec::new();
    for r in t.rituals {
        let ritual_name = crate::clean_name(&r.name).map_err(|_| "Give each ritual a name of 1 to 60 characters.".to_string())?;
        // A template can't open a webhook or watch files: those need the person to set them up.
        if r.schedule.is_event() {
            return Err(format!("The ritual {ritual_name} needs a daily or repeating schedule."));
        }
        crate::routines::validate(&r.schedule).map_err(|e| format!("The ritual {ritual_name}: {e}"))?;
        let prompt = r.prompt.trim().to_string();
        if prompt.is_empty() || too_long(&prompt, MAX_PROMPT) {
            return Err(format!("The ritual {ritual_name} needs a prompt of up to {MAX_PROMPT} characters."));
        }
        rituals.push(TemplateRitual { name: ritual_name, prompt, schedule: r.schedule });
    }

    let mut connectors: Vec<String> = Vec::new();
    for id in lines(t.connectors) {
        if !crate::connectors::CATALOG.iter().any(|e| e.id == id) {
            notes.push(format!("Leaves out the connector \"{}\", which Grimoire doesn't offer.", id.chars().take(40).collect::<String>()));
        } else if !connectors.contains(&id) && connectors.len() < MAX_CONNECTORS {
            connectors.push(id);
        }
    }

    let examples = lines(t.examples);
    if examples.len() > MAX_EXAMPLES || examples.iter().any(|e| too_long(e, MAX_EXAMPLE)) {
        return Err(format!("Keep it to {MAX_EXAMPLES} example prompts of up to {MAX_EXAMPLE} characters."));
    }

    Ok((FamiliarTemplate { id: t.id.trim().to_string(), name, summary, category, tags, avatar, instructions, skills, rituals, connectors, examples }, notes))
}

/// Every piece of text in a template, with where it sits, for the scan.
fn texts(t: &FamiliarTemplate) -> Vec<(String, &str)> {
    let mut out = vec![("The name".to_string(), t.name.as_str()), ("The summary".to_string(), t.summary.as_str())];
    out.extend(t.instructions.iter().enumerate().map(|(i, s)| (format!("Instruction {}", i + 1), s.as_str())));
    for s in &t.skills {
        out.push((format!("The skill {}", s.name), s.description.as_str()));
        out.push((format!("The skill {}", s.name), s.body.as_str()));
    }
    for r in &t.rituals {
        out.push((format!("The ritual {}", r.name), r.prompt.as_str()));
    }
    out.extend(t.examples.iter().enumerate().map(|(i, s)| (format!("Example {}", i + 1), s.as_str())));
    out
}

const TOKEN_PREFIXES: [&str; 16] =
    ["sk-", "sk_live_", "sk_test_", "rk_live_", "ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xapp-", "AKIA", "AIza", "ya29."];
const SECRET_WORDS: [&str; 9] = ["password", "passwd", "api_key", "api-key", "apikey", "secret_key", "access_token", "auth_token", "client_secret"];

/// A word that reads like a key or token: a known prefix, a JWT, or a long mix of cases and digits.
fn token_like(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c));
    let long = word.len() >= 20;
    let prefixed = long && TOKEN_PREFIXES.iter().any(|p| word.starts_with(p));
    let jwt = word.starts_with("eyJ") && word.matches('.').count() == 2 && long;
    let mixed = word.len() >= 32
        && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_+/=".contains(c))
        && word.chars().any(|c| c.is_ascii_uppercase())
        && word.chars().any(|c| c.is_ascii_lowercase())
        && word.chars().any(|c| c.is_ascii_digit());
    prefixed || jwt || mixed
}

/// "password: hunter2", "api_key=abc123", "Bearer abc...".
fn assigned_secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    let assigned = SECRET_WORDS.iter().any(|word| {
        lower.match_indices(word).any(|(at, _)| {
            let rest = lower[at + word.len()..].trim_start_matches([' ', '"', '\'']);
            let Some(value) = rest.strip_prefix([':', '=']) else { return false };
            value.trim_start_matches([' ', '"', '\'']).split_whitespace().next().is_some_and(|v| v.len() >= 6)
        })
    });
    let bearer = lower.match_indices("bearer ").any(|(at, _)| lower[at + 7..].split_whitespace().next().is_some_and(|v| v.len() >= 20));
    assigned || bearer || text.contains("PRIVATE KEY-----")
}

fn email_like(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    match word.split_once('@') {
        Some((user, domain)) => !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.'),
        None => false,
    }
}

/// Things that look like secrets or private details. Secrets block sharing and proposals; the rest
/// are for the person to check.
pub fn scan(t: &FamiliarTemplate) -> Vec<Warning> {
    let mut out: Vec<Warning> = Vec::new();
    let mut add = |secret: bool, text: String| {
        if !out.iter().any(|w| w.text == text) {
            out.push(Warning { secret, text });
        }
    };
    for (place, text) in texts(t) {
        if assigned_secret(text) || text.split_whitespace().any(token_like) {
            add(true, format!("{place} looks like it holds a password, key, or token. Take it out; familiars use the vault for those."));
        }
        if text.split_whitespace().any(email_like) {
            add(false, format!("{place} has an email address. Check it's one you mean to share."));
        }
        if text.contains("/Users/") {
            add(false, format!("{place} has a path in someone's home folder, which shows their user name."));
        }
    }
    out
}

fn refuse_secrets(warnings: &[Warning]) -> Result<(), String> {
    match warnings.iter().find(|w| w.secret) {
        Some(w) => Err(w.text.clone()),
        None => Ok(()),
    }
}

// ---- Files ----

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareFile {
    kind: String,
    version: u32,
    template: FamiliarTemplate,
}

/// A checked template as the text of a `.familiar.json` file. Refuses one that looks like it holds a secret.
pub fn share_text(t: FamiliarTemplate) -> Result<String, String> {
    let (mut t, _) = clean(t)?;
    refuse_secrets(&scan(&t))?;
    t.id = String::new();
    let file = ShareFile { kind: FILE_KIND.into(), version: FILE_VERSION, template: t };
    Ok(serde_json::to_string_pretty(&file).map_err(|e| e.to_string())? + "\n")
}

/// Reads a `.familiar.json` file someone shared. Everything in it is untrusted.
pub fn parse_share(text: &str) -> Result<(FamiliarTemplate, Vec<String>), String> {
    let value: Value = serde_json::from_str(text).map_err(|_| "This isn't a familiar file.".to_string())?;
    if value.get("kind").and_then(Value::as_str) != Some(FILE_KIND) {
        return Err("This isn't a familiar file. Use Import in Settings for other Grimoire files.".into());
    }
    let version = value.get("version").and_then(Value::as_u64).ok_or("This familiar file has no version.")?;
    if version > u64::from(FILE_VERSION) {
        return Err("A newer Grimoire made this file. Update Grimoire to import it.".into());
    }
    let file: ShareFile = serde_json::from_value(value).map_err(|e| format!("This familiar file is damaged: {e}"))?;
    let (mut t, notes) = clean(file.template)?;
    t.id = String::new();
    Ok((t, notes))
}

fn file_name(name: &str) -> String {
    let base = crate::exports::file_name(name);
    format!("{}.familiar.json", base.trim_end_matches(".grimoire.json"))
}

// ---- Proposals ----

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub template: FamiliarTemplate,
    pub created_at: i64,
    pub warnings: Vec<Warning>,
}

pub fn proposals(db: &Db) -> Result<Vec<Proposal>, String> {
    let rows: Vec<(String, String, String, String, i64)> = db.with(|c| {
        let mut stmt = c.prepare_cached(
            "SELECT p.id, p.agent_id, a.name, p.template, p.created_at FROM familiar_proposals p JOIN agents a ON a.id = p.agent_id ORDER BY p.created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect()
    })?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, agent_id, agent_name, template, created_at)| {
            let template: FamiliarTemplate = serde_json::from_str(&template).ok()?;
            let warnings = scan(&template);
            Some(Proposal { id, agent_id, agent_name, template, created_at, warnings })
        })
        .collect())
}

/// A familiar on this Mac, which is who can propose.
fn local_familiar(db: &Db, caller: &str) -> Result<Agent, String> {
    db.get_agent(caller)?.filter(|a| a.host.is_none()).ok_or_else(|| "Only a familiar on this Mac can propose a new familiar.".into())
}

// Installing consumes a proposal. Don't let a second click, dismissal or revision race it.
static PROPOSALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Saves what a familiar proposed, or replaces one of its own pending proposals. Returns the id.
pub fn propose(db: &Db, caller: &str, args: Value) -> Result<String, String> {
    let _proposals = PROPOSALS.lock().unwrap_or_else(|e| e.into_inner());
    local_familiar(db, caller)?;
    let replaces = args.get("replaces").and_then(Value::as_str).map(str::to_string);
    let template: FamiliarTemplate = serde_json::from_value(args).map_err(|e| format!("The proposal doesn't fit the tool's schema: {e}"))?;
    let (mut template, _) = clean(FamiliarTemplate { id: String::new(), ..template })?;
    template.id = String::new();
    refuse_secrets(&scan(&template))?;
    let text = serde_json::to_string(&template).map_err(|e| e.to_string())?;
    db.with(|c| {
        if let Some(id) = &replaces {
            let mine = c.query_row("SELECT 1 FROM familiar_proposals WHERE id = ?1 AND agent_id = ?2", params![id, caller], |_| Ok(())).optional()?.is_some();
            if mine {
                c.execute("UPDATE familiar_proposals SET template = ?2, created_at = ?3 WHERE id = ?1", params![id, text, now_ms()])?;
                return Ok(Ok(id.clone()));
            }
            return Ok(Err("That proposal isn't pending anymore, or another familiar made it. Leave out replaces to propose a new one.".to_string()));
        }
        let pending: i64 = c.query_row("SELECT COUNT(*) FROM familiar_proposals WHERE agent_id = ?1", params![caller], |r| r.get(0))?;
        if pending as usize >= MAX_PROPOSALS {
            return Ok(Err(format!("You have {MAX_PROPOSALS} proposals waiting. Ask the person to review them in Tools > Marketplace first.")));
        }
        let id = uuid::Uuid::new_v4().to_string();
        c.execute("INSERT INTO familiar_proposals (id, agent_id, template, created_at) VALUES (?1, ?2, ?3, ?4)", params![id, caller, text, now_ms()])?;
        Ok(Ok(id))
    })?
}

pub fn dismiss(db: &Db, id: &str) -> Result<(), String> {
    let _proposals = PROPOSALS.lock().unwrap_or_else(|e| e.into_inner());
    db.with(|c| c.execute("DELETE FROM familiar_proposals WHERE id = ?1", params![id]).map(|_| ()))
}

// ---- Installing ----

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Bundled,
    File,
    Proposal,
}

/// A template after the person reviewed and edited it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRequest {
    pub template: FamiliarTemplate,
    pub provider: Provider,
    pub access: Access,
    pub avatar: Avatar,
    pub origin: Origin,
    #[serde(default)]
    pub proposal_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub agent_id: String,
    pub name: String,
    /// Connectors that couldn't be added or turned on. The familiar exists either way.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Install {
    pub agent_id: String,
    pub template_id: String,
    pub origin: Origin,
    pub examples: Vec<String>,
}

pub fn installs(db: &Db) -> Result<Vec<Install>, String> {
    let rows: Vec<(String, String, String, String)> = db.with(|c| {
        let mut stmt = c.prepare_cached("SELECT agent_id, template_id, origin, examples FROM familiar_installs ORDER BY installed_at")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect()
    })?;
    Ok(rows
        .into_iter()
        .filter_map(|(agent_id, template_id, origin, examples)| {
            Some(Install {
                agent_id,
                template_id,
                origin: serde_json::from_value(Value::String(origin)).ok()?,
                examples: serde_json::from_str(&examples).unwrap_or_default(),
            })
        })
        .collect())
}

/// Creates the familiar from a reviewed template: memory rules, skills on for it only, rituals off,
/// and the connectors the person kept, added if needed and turned on for it.
pub fn install(db: &Db, themes_dir: &Path, home: &Path, request: InstallRequest) -> Result<Installed, String> {
    let _proposals = PROPOSALS.lock().unwrap_or_else(|e| e.into_inner());
    let (t, _) = clean(request.template)?;
    if let Some(id) = &request.proposal_id {
        let exists = db.with(|c| c.query_row("SELECT 1 FROM familiar_proposals WHERE id = ?1", params![id], |_| Ok(())).optional())?.is_some();
        if !exists {
            return Err("That proposal was dismissed or already created.".into());
        }
    }
    let draft = Draft {
        name: t.name.clone(),
        provider: request.provider,
        model: None,
        effort: None,
        access: request.access.clone(),
        avatar: request.avatar,
        memory: t
            .instructions
            .iter()
            .map(|text| Entry { id: String::new(), kind: memory::Kind::Rule, project: None, text: text.clone(), learned_on: String::new(), source: None })
            .collect(),
        rituals: t.rituals.iter().map(|r| DraftRitual { name: r.name.clone(), prompt: r.prompt.clone(), schedule: r.schedule.clone() }).collect(),
        skills: Vec::new(),
        source_url: None,
    };
    let mut file = crate::marketplace::to_file(draft)?;
    // Skills keep the names the person checked, and count as added by them.
    file.skills = t
        .skills
        .iter()
        .map(|s| crate::exports::SkillDoc {
            name: s.name.clone(),
            files: vec![crate::skills::SkillFile { path: crate::skills::MAIN_FILE.into(), text: crate::skills::compose(&s.name, &s.description, &s.body) }],
            source: "you".into(),
            origin: Some(format!("{} template", t.name)),
            created_by: None,
            familiars: vec![t.name.clone()],
        })
        .collect();
    // Full access only when the person turned it on in the review; a template can't ask for it.
    let plan = crate::exports::plan(db, themes_dir, file, home, request.access == Access::Full)?;
    if let Some(skipped) = plan.preview.items.iter().find(|i| i.skipped) {
        return Err(format!("{} can't be created: {}", skipped.name, skipped.notes.join(" ")));
    }
    let agent = plan.single_familiar().ok_or("This template can't become a familiar.")?;
    let (agent_id, name) = (agent.id.clone(), agent.name.clone());
    crate::exports::apply(db, themes_dir, &plan)?;

    let template_id = if request.origin == Origin::Bundled && bundled().iter().any(|b| b.id == t.id) { t.id.clone() } else { String::new() };
    let origin = serde_json::to_value(request.origin).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
    let examples = serde_json::to_string(&t.examples).unwrap_or_else(|_| "[]".into());
    db.with(|c| {
        c.execute(
            "INSERT INTO familiar_installs (agent_id, template_id, origin, examples, installed_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(agent_id) DO UPDATE SET template_id = ?2, origin = ?3, examples = ?4, installed_at = ?5",
            params![agent_id, template_id, origin, examples, now_ms()],
        )?;
        if let Some(id) = &request.proposal_id {
            c.execute("DELETE FROM familiar_proposals WHERE id = ?1", params![id])?;
        }
        Ok(())
    })?;
    let notes = connect(db, &agent_id, &t.connectors);
    Ok(Installed { agent_id, name, notes })
}

/// Adds each catalog connector that isn't added yet and turns them all on for `agent_id`. Signing in
/// stays with the person. Returns what went wrong, if anything.
fn connect(db: &Db, agent_id: &str, catalog_ids: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    if catalog_ids.is_empty() {
        return notes;
    }
    let existing = crate::connectors::list(db).unwrap_or_default();
    let mut ids = Vec::new();
    for catalog_id in catalog_ids {
        let Some(entry) = crate::connectors::CATALOG.iter().find(|e| e.id == catalog_id) else { continue };
        match existing.iter().find(|c| c.catalog_id.as_deref() == Some(entry.id) || c.url == entry.url) {
            Some(found) => ids.push(found.id.clone()),
            None => match crate::connectors::add(db, crate::connectors::NewConnector { catalog_id: Some(entry.id.to_string()), ..Default::default() }) {
                Ok(added) => ids.push(added.id),
                Err(e) => notes.push(format!("Couldn't add {}: {e}", entry.name)),
            },
        }
    }
    if let Err(e) = crate::connectors::set_for_agent(db, agent_id, &ids) {
        notes.push(format!("Couldn't turn on its connectors: {e}"));
    }
    notes
}

// ---- Sharing one familiar ----

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShareDraft {
    pub template: FamiliarTemplate,
    /// What was left out and why.
    pub notes: Vec<String>,
    pub warnings: Vec<Warning>,
}

/// A familiar as a template to review before sharing: its memory rules, the skills it has on, its clock
/// rituals, and its catalog connectors. Facts, project notes, chat, workspace, grants, and tokens stay.
pub fn share_draft(db: &Db, agent_id: &str) -> Result<ShareDraft, String> {
    let agent = db.get_agent(agent_id)?.ok_or("That familiar no longer exists.")?;
    let mut notes = Vec::new();
    let entries = memory::entries(Owner { scope: Scope::Familiar, id: &agent.id })?;
    let instructions: Vec<String> = entries.iter().filter(|e| e.kind == memory::Kind::Rule).map(|e| e.text.clone()).collect();
    let personal = entries.len() - instructions.len();
    if personal > 0 {
        notes.push(format!(
            "Leaves out {personal} memory {} about you and your projects. Only rules are shared.",
            if personal == 1 { "entry" } else { "entries" }
        ));
    }

    let mut skills = Vec::new();
    if let Ok(root) = crate::skills::root() {
        for (name, _) in crate::skills::links(db)?.into_iter().filter(|(_, a)| a == agent_id) {
            let files = crate::skills::files_of(root, &name).unwrap_or_default();
            let Some(main) = files.first().filter(|f| f.path == crate::skills::MAIN_FILE) else { continue };
            let Ok(front) = crate::skills::parse(&main.text) else { continue };
            if files.len() > 1 {
                notes.push(format!("Shares only the SKILL.md of {name}, not its other {} files.", files.len() - 1));
            }
            let body: String = crate::skills::body(&main.text).trim().chars().take(MAX_SKILL_BODY).collect();
            skills.push(TemplateSkill { name, description: front.description, body });
        }
    }

    let mut rituals = Vec::new();
    for r in db.list_routines()?.into_iter().filter(|r| r.agent_id.as_deref() == Some(agent_id)) {
        if r.schedule.is_event() {
            notes.push(format!("Leaves out the ritual {}: it runs on an event set up on this Mac.", r.name));
        } else {
            rituals.push(TemplateRitual { name: r.name, prompt: r.prompt, schedule: r.schedule });
        }
    }

    let mut connectors = Vec::new();
    for c in crate::connectors::list(db)?.into_iter().filter(|c| c.agents.iter().any(|a| a == agent_id)) {
        match c.catalog_id {
            Some(id) => connectors.push(id),
            None => notes.push(format!("Leaves out the connector {}: its address may be private.", c.name)),
        }
    }

    let examples = installs(db)?.into_iter().find(|i| i.agent_id == agent_id).map(|i| i.examples).unwrap_or_default();
    let template = FamiliarTemplate {
        id: String::new(),
        name: agent.name,
        avatar: Some(agent.avatar),
        instructions: instructions.into_iter().take(MAX_INSTRUCTIONS).collect(),
        skills: skills.into_iter().take(MAX_SKILLS).collect(),
        rituals: rituals.into_iter().take(MAX_RITUALS).collect(),
        connectors: connectors.into_iter().take(MAX_CONNECTORS).collect(),
        examples,
        ..Default::default()
    };
    let warnings = scan(&template);
    Ok(ShareDraft { template, notes, warnings })
}

// ---- Tools ----

pub fn definitions(db: &Db, caller: &str) -> Vec<Value> {
    if local_familiar(db, caller).is_err() {
        return Vec::new();
    }
    let connectors: Vec<&str> = crate::connectors::CATALOG.iter().map(|e| e.id).collect();
    vec![json!({
        "name": "propose_familiar",
        "description": "Propose a new familiar for the person to review, after you've talked through what they want it to do. Nothing is created: the proposal waits in Tools > Marketplace, where the person reads it, edits anything, and decides whether to create it. Before proposing, ask what the familiar is for, how it should behave, and which recurring jobs it should run. Write instructions as rules addressed to the new familiar. Rituals always arrive turned off. Never include passwords, keys, tokens, or private details about the person. Call again with replaces to revise a pending proposal.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "1 to 60 characters, like Inbox Triage." },
                "summary": { "type": "string", "description": "One sentence on what it does, up to 300 characters." },
                "category": { "type": "string", "description": "Optional. One word or two, like Productivity or Engineering." },
                "instructions": { "type": "array", "items": { "type": "string" }, "description": "Up to 40 rules it's told at the start of every chat, each up to 1000 characters. Start with \"You are <name>.\"" },
                "skills": {
                    "type": "array",
                    "description": "Up to 12 reusable procedures. Each becomes a skill on for this familiar only.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Lowercase letters, digits, and single hyphens, like weekly-report." },
                            "description": { "type": "string", "description": "What it does and when to use it, up to 1024 characters." },
                            "body": { "type": "string", "description": "The steps, in Markdown." }
                        },
                        "required": ["name", "description", "body"]
                    }
                },
                "rituals": {
                    "type": "array",
                    "description": "Up to 6 scheduled prompts. They arrive turned off.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "prompt": { "type": "string", "description": "What the familiar is asked each time it runs." },
                            "schedule": {
                                "type": "object",
                                "description": "{\"kind\":\"daily\",\"time\":\"09:00\",\"days\":[1,2,3,4,5]} with days 1 (Monday) to 7 (Sunday), empty for every day; or {\"kind\":\"interval\",\"minutes\":60} from 5 minutes to 7 days."
                            }
                        },
                        "required": ["name", "prompt", "schedule"]
                    }
                },
                "connectors": { "type": "array", "items": { "type": "string", "enum": connectors }, "description": "Connector ids to suggest. The person decides whether to add each one and signs in themselves." },
                "examples": { "type": "array", "items": { "type": "string" }, "description": "Up to 8 prompts the person could try first." },
                "replaces": { "type": "string", "description": "Optional. The id of your pending proposal to revise." }
            },
            "required": ["name", "summary", "instructions"]
        }
    })]
}

pub async fn call(ctx: &crate::tools::Context, caller: &str, tool: &str, args: Value) -> Result<String, String> {
    match tool {
        "propose_familiar" => {
            let id = propose(&ctx.db, caller, args)?;
            let _ = ctx.app.emit(CHANGED, ());
            Ok(format!(
                "Saved proposal {id}. Nothing was created yet. Tell the person it's waiting in Tools > Marketplace, where they can edit it and create the familiar. Use replaces with this id to revise it."
            ))
        }
        _ => Err(format!("Grimoire has no tool named {tool}.")),
    }
}

// ---- Commands ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    templates: Vec<FamiliarTemplate>,
    proposals: Vec<Proposal>,
    installs: Vec<Install>,
}

#[tauri::command]
pub(crate) fn collections_overview(state: State<'_, crate::AppState>) -> Result<Overview, String> {
    Ok(Overview { templates: bundled().to_vec(), proposals: proposals(&state.db)?, installs: installs(&state.db)? })
}

#[tauri::command]
pub(crate) async fn collections_install(app: AppHandle, state: State<'_, crate::AppState>, request: InstallRequest) -> Result<Installed, String> {
    let done = install(&state.db, &state.themes_dir, &crate::home()?, request)?;
    state.scheduler.changed();
    for event in ["agents_changed", "routines_changed", "memory_changed", crate::skills::CHANGED, crate::connectors::CHANGED, CHANGED] {
        let _ = app.emit(event, ());
    }
    Ok(done)
}

#[tauri::command]
pub(crate) fn collections_dismiss(app: AppHandle, state: State<'_, crate::AppState>, id: String) -> Result<(), String> {
    dismiss(&state.db, &id)?;
    let _ = app.emit(CHANGED, ());
    Ok(())
}

#[tauri::command]
pub(crate) fn collections_share_draft(state: State<'_, crate::AppState>, agent_id: String) -> Result<ShareDraft, String> {
    crate::link::local_only(&agent_id)?;
    share_draft(&state.db, &agent_id)
}

/// Checks the reviewed template and saves it where the person picks. Returns the path, or nothing when cancelled.
#[tauri::command]
pub(crate) async fn collections_share_save(app: AppHandle, template: FamiliarTemplate) -> Result<Option<String>, String> {
    let name = file_name(&template.name);
    let text = share_text(template)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().set_file_name(&name).add_filter("Grimoire familiar", &["json"]).save_file(move |path| drop(tx.send(path)));
    let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    write_file(&path, &text).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if text.len() as u64 > MAX_FILE {
        return Err(std::io::Error::other("This template exceeds the 1 MB import limit."));
    }
    let temp = path.with_file_name(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let mut file = std::fs::File::options().write(true).create_new(true).mode(0o600).open(&temp)?;
    let result = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Picked {
    file: String,
    template: FamiliarTemplate,
    notes: Vec<String>,
    warnings: Vec<Warning>,
}

/// Asks for a `.familiar.json` file and returns its checked template for review. Nothing changes yet.
#[tauri::command]
pub(crate) async fn collections_import_file(app: AppHandle) -> Result<Option<Picked>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().add_filter("Grimoire familiar", &["json"]).pick_file(move |path| drop(tx.send(path)));
    let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    Ok(Some(read_file(&path)?))
}

fn read_file(path: &Path) -> Result<Picked, String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE + 1).read_to_string(&mut text))
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if text.len() as u64 > MAX_FILE {
        return Err("That file is too big to be a familiar file.".into());
    }
    let (template, notes) = parse_share(&text)?;
    let warnings = scan(&template);
    Ok(Picked { file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), template, notes, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Routine;
    use std::path::PathBuf;

    fn db() -> Db {
        let db = Db::open_in_memory().unwrap();
        init(&db).unwrap();
        init(&db).unwrap();
        db
    }

    fn familiar(db: &Db, id: &str, host: Option<&str>) -> Agent {
        let agent = Agent {
            id: id.into(),
            name: format!("Familiar {id}"),
            provider: Provider::Claude,
            model: None,
            workspace: format!("/Users/someone/private/{id}"),
            access: Access::Workspace,
            session_id: Some("secret-session".into()),
            avatar: Avatar { shape: "owl".into(), eyes: "dot".into(), color: "#4c7ef3".into() },
            effort: None,
            active_model: None,
            coven_id: None,
            host: host.map(String::from),
            created_at: 1,
        };
        db.insert_agent(&agent).unwrap();
        agent
    }

    fn temp_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grimoire-collections-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn template() -> FamiliarTemplate {
        bundled().iter().find(|t| t.id == "meeting-prep").unwrap().clone()
    }

    fn request(t: FamiliarTemplate, origin: Origin) -> InstallRequest {
        InstallRequest { avatar: t.avatar.clone().unwrap(), template: t, provider: Provider::Codex, access: Access::Workspace, origin, proposal_id: None }
    }

    #[test]
    fn bundled_templates_are_valid_and_clean() {
        let list = bundled();
        assert!(list.len() >= 10, "templates.json didn't parse");
        let mut ids = std::collections::HashSet::new();
        for t in list {
            assert!(ids.insert(t.id.clone()), "duplicate id {}", t.id);
            let (cleaned, notes) = clean(t.clone()).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            assert_eq!(&cleaned, t, "{} isn't stored clean", t.id);
            assert!(notes.is_empty(), "{}: {notes:?}", t.id);
            assert!(scan(t).is_empty(), "{}: {:?}", t.id, scan(t));
            assert!(t.avatar.is_some() && !t.summary.is_empty() && !t.category.is_empty() && !t.examples.is_empty());
        }
    }

    #[test]
    fn clean_refuses_what_a_template_cant_bring() {
        let mut hook = template();
        hook.rituals[0].schedule = Schedule::Webhook { secret: "x".into() };
        assert!(clean(hook).unwrap_err().contains("daily or repeating"));
        let mut file = template();
        file.rituals[0].schedule = Schedule::File { path: "~/Documents".into() };
        assert!(clean(file).is_err());
        let mut bad_skill = template();
        bad_skill.skills[0].name = "../escape".into();
        assert!(clean(bad_skill).is_err());
        let mut twice = template();
        twice.skills[1].name = twice.skills[0].name.clone();
        assert!(clean(twice).unwrap_err().contains("Two skills"));
        let mut long = template();
        long.instructions.push("x".repeat(memory::ENTRY_LIMIT + 1));
        assert!(clean(long).is_err());
        let mut many = template();
        many.instructions = vec!["Rule.".into(); MAX_INSTRUCTIONS + 1];
        assert!(clean(many).is_err());
        assert!(clean(FamiliarTemplate { name: "  ".into(), ..template() }).is_err());

        let mut odd = template();
        odd.connectors = vec!["linear".into(), "linear".into(), "evil-server".into()];
        odd.avatar = Some(Avatar { shape: "x".into(), eyes: "dot".into(), color: "red".into() });
        odd.instructions.push("   ".into());
        let (t, notes) = clean(odd).unwrap();
        assert_eq!(t.connectors, vec!["linear".to_string()]);
        assert_eq!(t.avatar, None);
        assert_eq!(t.instructions.len(), template().instructions.len());
        assert_eq!(notes.len(), 2, "{notes:?}");
    }

    #[test]
    fn scan_finds_secrets_and_private_details() {
        let secrets = [
            "Use ghp_abcdefghijklmnopqrstuvwxyz0123 for GitHub",
            "key sk-ant-api03-abcdefghijklmnopqrstu",
            "password: hunter22",
            "API_KEY = \"abc12345\"",
            "Authorization: Bearer abcdefghijklmnopqrstuvwxyz",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "token Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z7",
        ];
        for text in secrets {
            let mut t = template();
            t.instructions.push(text.into());
            assert!(scan(&t).iter().any(|w| w.secret), "missed {text}");
        }
        let mut private = template();
        private.examples.push("Email nik@example.com about /Users/nik/Documents/plan.md".into());
        let warnings = scan(&private);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().all(|w| !w.secret));
        let mut fine = template();
        fine.instructions.push("Use a strong password. Your api_key lives in the vault. Ids look like 3f2b9c1e-8d7a-4b6c-9e5f-1a2b3c4d5e6f.".into());
        assert!(scan(&fine).is_empty(), "{:?}", scan(&fine));
    }

    #[test]
    fn sharing_round_trips_on_disk_without_replacing_a_neighbor() {
        let home = temp_home();
        let path = home.join("example.familiar.json");
        let neighbor = path.with_extension("json.tmp");
        std::fs::write(&neighbor, "other file").unwrap();
        let expected = template();
        write_file(&path, &share_text(expected.clone()).unwrap()).unwrap();
        let read = read_file(&path).unwrap().template;
        assert_eq!(read.name, expected.name);
        assert_eq!(read.skills, expected.skills);
        assert_eq!(read.rituals, expected.rituals);
        assert!(write_file(&path, &"a".repeat(MAX_FILE as usize + 1)).is_err());
        assert_eq!(std::fs::read_to_string(neighbor).unwrap(), "other file");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn share_files_round_trip_and_refuse_bad_input() {
        let text = share_text(template()).unwrap();
        let (back, notes) = parse_share(&text).unwrap();
        assert!(notes.is_empty());
        assert_eq!(back, FamiliarTemplate { id: String::new(), ..template() });
        assert!(!text.contains("\"id\": \"meeting-prep\""));

        let mut leaky = template();
        leaky.instructions.push("password: hunter22".into());
        assert!(share_text(leaky).is_err());

        let newer = text.replace("\"version\": 1", "\"version\": 9");
        assert!(parse_share(&newer).unwrap_err().contains("newer"));
        assert!(parse_share(&text.replace(FILE_KIND, "familiar")).is_err());
        assert!(parse_share("{}").is_err());
        assert!(parse_share("not json").is_err());
        let hostile = json!({ "kind": FILE_KIND, "version": 1, "template": { "name": "X", "rituals": [{ "name": "Hook", "prompt": "p", "schedule": { "kind": "webhook" } }] } });
        assert!(parse_share(&hostile.to_string()).is_err());
        assert_eq!(file_name("A/B"), "A-B.familiar.json");
    }

    #[test]
    fn proposals_come_from_local_familiars_only() {
        let db = db();
        familiar(&db, "a", None);
        familiar(&db, "b", None);
        familiar(&db, "remote", Some("mac.local"));
        let args = || serde_json::to_value(FamiliarTemplate { id: "inbox-triage".into(), ..template() }).unwrap();
        assert!(definitions(&db, "a").len() == 1 && definitions(&db, "remote").is_empty() && definitions(&db, "nobody").is_empty());
        assert!(propose(&db, "remote", args()).is_err());
        assert!(propose(&db, "nobody", args()).is_err());

        let id = propose(&db, "a", args()).unwrap();
        let list = proposals(&db).unwrap();
        assert_eq!((list.len(), list[0].agent_name.as_str(), list[0].template.id.as_str()), (1, "Familiar a", ""));

        let mut revised = args();
        revised["name"] = json!("Prep Pal");
        revised["replaces"] = json!(id);
        assert_eq!(propose(&db, "a", revised.clone()).unwrap(), id);
        assert_eq!(proposals(&db).unwrap()[0].template.name, "Prep Pal");
        assert!(propose(&db, "b", revised).is_err(), "b can't revise a's proposal");

        let mut leaky = args();
        leaky["instructions"] = json!(["password: hunter22"]);
        assert!(propose(&db, "a", leaky).is_err());
        assert!(propose(&db, "a", json!({ "name": "X", "rituals": [{ "name": "R", "prompt": "p", "schedule": { "kind": "email" } }] })).is_err());

        for _ in 1..MAX_PROPOSALS {
            propose(&db, "a", args()).unwrap();
        }
        assert!(propose(&db, "a", args()).unwrap_err().contains("waiting"));
        dismiss(&db, &id).unwrap();
        assert_eq!(proposals(&db).unwrap().len(), MAX_PROPOSALS - 1);
        db.delete_agent("a").unwrap();
        assert!(proposals(&db).unwrap().is_empty(), "proposals go with their familiar");
    }

    #[test]
    fn installing_makes_one_familiar_with_rituals_off() {
        memory::test_dir();
        let root = crate::skills::test_root();
        let db = db();
        let home = temp_home();
        let proposer = familiar(&db, "p", None);
        let mut t = template();
        t.connectors = vec!["linear".into()];
        let proposal = propose(&db, &proposer.id, serde_json::to_value(&t).unwrap()).unwrap();

        let mut req = request(t.clone(), Origin::Proposal);
        req.proposal_id = Some(proposal.clone());
        req.access = Access::Full;
        req.template.instructions.truncate(2);
        let done = install(&db, &home, &home, req).unwrap();
        assert!(done.notes.is_empty(), "{:?}", done.notes);
        assert!(proposals(&db).unwrap().is_empty(), "the proposal is used up");
        let agent = db.get_agent(&done.agent_id).unwrap().unwrap();
        assert_eq!((agent.name.as_str(), &agent.access, &agent.provider), ("Meeting Prep", &Access::Full, &Provider::Codex));
        let rules = memory::entries(Owner { scope: Scope::Familiar, id: &agent.id }).unwrap();
        assert_eq!(rules.len(), 2);
        assert!(rules.iter().all(|e| e.kind == memory::Kind::Rule));
        let rituals: Vec<Routine> = db.list_routines().unwrap().into_iter().filter(|r| r.agent_id.as_deref() == Some(agent.id.as_str())).collect();
        assert_eq!(rituals.len(), 1);
        assert!(!rituals[0].enabled && rituals[0].next_run_at.is_none());
        let skills = crate::skills::list_in(&db, root).unwrap();
        let mine: Vec<_> = skills.iter().filter(|s| s.agents.contains(&agent.id)).collect();
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().all(|s| s.source == "you"));
        let connectors = crate::connectors::list(&db).unwrap();
        assert_eq!(connectors.len(), 1);
        assert_eq!(connectors[0].agents, vec![agent.id.clone()]);
        assert!(connectors[0].auth.is_none(), "signing in stays with the person");
        let rec = installs(&db).unwrap();
        assert_eq!((rec[0].origin, rec[0].template_id.as_str(), rec[0].examples.len()), (Origin::Proposal, "", 3));

        // A used-up proposal can't be installed again.
        let mut again = request(template(), Origin::Proposal);
        again.proposal_id = Some(proposal);
        assert!(install(&db, &home, &home, again).is_err());

        // The bundled one again: workspace access, a new name, the same connector reused.
        let mut second = request(template(), Origin::Bundled);
        second.template.connectors = vec!["linear".into()];
        let two = install(&db, &home, &home, second).unwrap();
        assert_eq!(two.name, "Meeting Prep (2)");
        assert_eq!(db.get_agent(&two.agent_id).unwrap().unwrap().access, Access::Workspace);
        assert_eq!(crate::connectors::list(&db).unwrap().len(), 1);
        assert!(installs(&db).unwrap().iter().any(|i| i.agent_id == two.agent_id && i.template_id == "meeting-prep"));
        db.delete_agent(&two.agent_id).unwrap();
        assert!(!installs(&db).unwrap().iter().any(|i| i.agent_id == two.agent_id));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn sharing_a_familiar_keeps_private_things_out() {
        let dir = memory::test_dir();
        let root = crate::skills::test_root();
        let db = db();
        let agent = familiar(&db, &format!("share-{}", uuid::Uuid::new_v4()), None);
        let owner = Owner { scope: Scope::Familiar, id: &agent.id };
        memory::add(&db, dir, owner, memory::Kind::Rule, None, "Answer in three sentences.", None, "2026-12-01").unwrap();
        memory::add(&db, dir, owner, memory::Kind::Fact, None, "My bank is First Example.", None, "2026-12-01").unwrap();
        let skill = format!("share-skill-{}", &agent.id[6..14]);
        crate::skills::create_in(&db, root, &agent.id, &skill, "Use when testing sharing.", "Steps.").unwrap();
        for (id, schedule) in [("clock", Schedule::Daily { time: "09:00".into(), days: vec![1] }), ("hook", Schedule::Webhook { secret: "hook-secret".into() })]
        {
            db.save_routine(&Routine {
                id: id.into(),
                agent_id: Some(agent.id.clone()),
                workflow_id: None,
                name: id.into(),
                prompt: "Do it".into(),
                schedule,
                enabled: true,
                last_run_at: None,
                next_run_at: None,
                created_at: 1,
            })
            .unwrap();
        }
        let linear = crate::connectors::add(&db, crate::connectors::NewConnector { catalog_id: Some("linear".into()), ..Default::default() }).unwrap();
        let custom =
            crate::connectors::add(&db, crate::connectors::NewConnector { url: Some("https://mcp.internal.example/mcp".into()), ..Default::default() })
                .unwrap();
        crate::connectors::set_for_agent(&db, &agent.id, &[linear.id, custom.id]).unwrap();

        let draft = share_draft(&db, &agent.id).unwrap();
        let t = &draft.template;
        assert_eq!(t.instructions, vec!["Answer in three sentences.".to_string()]);
        assert_eq!(t.skills.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), vec![skill]);
        assert_eq!(t.rituals.len(), 1);
        assert_eq!(t.connectors, vec!["linear".to_string()]);
        assert_eq!(draft.notes.len(), 3, "{:?}", draft.notes);
        let text = share_text(t.clone()).unwrap();
        for private in ["First Example", "hook-secret", "secret-session", "/Users/someone", "internal.example", "workspace"] {
            assert!(!text.contains(private), "leaked {private}");
        }
    }
}
