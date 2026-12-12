use crate::db::{now_ms, CheckWhen, Db, StepCheck, Workflow, WorkflowStep};
use crate::runtime::{Runtime, TurnOutcome};
use crate::workflow_runs::{self, RunDetail};
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

/// How many times one check may send a spell to its step before the cast stops.
pub const MAX_LOOPS: u32 = 3;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowProgress {
    pub workflow_id: String,
    pub run_id: String,
    /// The first step running now, counting from 1.
    pub step: usize,
    pub total: usize,
    pub agent_id: Option<String>,
    /// Every step running now, counting from 1: more than one for steps that run alongside each other.
    pub steps: Vec<usize>,
    /// The familiars of those steps.
    pub agents: Vec<String>,
    pub state: &'static str,
    pub error: Option<String>,
}

/// Fills `{{input}}` and `{{previous}}` in a step's prompt. When the step doesn't use `{{previous}}`, the
/// previous reply goes at the end. `several` says the previous text joins replies from steps that ran together.
pub fn step_prompt(template: &str, input: &str, previous: Option<&str>, several: bool) -> String {
    let previous_text = previous.unwrap_or(input);
    let mut prompt = template.replace("{{input}}", input).replace("{{previous}}", previous_text);
    if let Some(previous) = previous.filter(|p| !p.trim().is_empty()) {
        if !template.contains("{{previous}}") {
            let heading = if several { "Results from the previous steps" } else { "Result from the previous step" };
            prompt = format!("{prompt}\n\n{heading}:\n{previous}");
        }
    }
    prompt.trim().to_string()
}

/// The steps that start together: each group is a step and the steps after it that run alongside it.
pub fn groups(steps: &[WorkflowStep]) -> Vec<Range<usize>> {
    let mut groups: Vec<Range<usize>> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        match groups.last_mut() {
            Some(group) if step.parallel => group.end = index + 1,
            _ => groups.push(index..index + 1),
        }
    }
    groups
}

/// Joins the replies of steps that ran together, each under its familiar's name.
pub fn join_replies(replies: &[(usize, &str, &str)]) -> String {
    if let [(_, _, text)] = replies {
        return text.to_string();
    }
    replies
        .iter()
        .map(|(step, name, text)| {
            let shared = replies.iter().filter(|(_, other, _)| other == name).count() > 1;
            let label = if shared { format!("{name} (step {})", step + 1) } else { name.to_string() };
            format!("{label} replied:\n{}", text.trim())
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl StepCheck {
    /// Whether the reply sends the spell to `go_to`. Case doesn't matter.
    pub fn matches(&self, reply: &str) -> bool {
        let found = reply.to_lowercase().contains(&self.phrase.to_lowercase());
        match self.when {
            CheckWhen::Contains => found,
            CheckWhen::Lacks => !found,
        }
    }
}

pub fn validate(workflow: &Workflow, agent_exists: impl Fn(&str) -> bool) -> Result<(), String> {
    if workflow.name.trim().is_empty() {
        return Err("Give the spell a name.".into());
    }
    if workflow.steps.is_empty() {
        return Err("Add at least one step.".into());
    }
    if workflow.steps[0].parallel {
        return Err("Step 1 can't run alongside a previous step.".into());
    }
    for (index, step) in workflow.steps.iter().enumerate() {
        let n = index + 1;
        if !agent_exists(&step.agent_id) {
            return Err(format!("Step {n} needs a familiar."));
        }
        if step.prompt.trim().is_empty() {
            return Err(format!("Step {n} needs instructions."));
        }
        if let Some(check) = &step.check {
            if check.phrase.trim().is_empty() {
                return Err(format!("Step {n}'s check needs a phrase to look for."));
            }
            let Some(target) = workflow.steps.get(check.go_to) else {
                return Err(format!("Step {n}'s check goes to a step that doesn't exist."));
            };
            if target.parallel {
                return Err(format!(
                    "Step {n}'s check can't go to step {}, because that step runs alongside the one before it. Pick the first step of the group.",
                    check.go_to + 1
                ));
            }
        }
    }
    Ok(())
}

/// Creates or updates a workflow after trimming and validating it. `created_by` applies only to new
/// workflows; an edit keeps the original creator.
pub fn save(db: &Db, id: Option<&str>, name: &str, steps: Vec<WorkflowStep>, created_by: Option<String>) -> Result<Workflow, String> {
    let existing = match id {
        Some(id) => db.list_workflows()?.into_iter().find(|w| w.id == id),
        None => None,
    };
    let workflow = Workflow {
        id: existing.as_ref().map(|w| w.id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        name: name.trim().to_string(),
        steps: steps
            .into_iter()
            .map(|s| WorkflowStep {
                prompt: s.prompt.trim().to_string(),
                check: s.check.map(|c| StepCheck { phrase: c.phrase.trim().to_string(), ..c }),
                ..s
            })
            .collect(),
        created_at: existing.as_ref().map(|w| w.created_at).unwrap_or_else(now_ms),
        created_by: match existing {
            Some(w) => w.created_by,
            None => created_by,
        },
    };
    let agents = db.list_agents()?;
    validate(&workflow, |id| agents.iter().any(|a| a.id == id))?;
    db.save_workflow(&workflow)?;
    Ok(workflow)
}

/// Sends one step's prompt to a familiar and waits for the reply. The runtime in the app, a fake in tests.
pub trait Turns: Clone + Send + Sync + 'static {
    fn turn(&self, agent_id: String, prompt: String, source: String) -> impl Future<Output = TurnOutcome> + Send + 'static;
}

impl Turns for Arc<Runtime> {
    fn turn(&self, agent_id: String, prompt: String, source: String) -> impl Future<Output = TurnOutcome> + Send + 'static {
        let runtime = self.clone();
        async move { runtime.send_and_wait(&agent_id, prompt, Some(&source)).await }
    }
}

pub type Emit = Arc<dyn Fn(WorkflowProgress) + Send + Sync>;

/// One cast in progress.
pub struct Cast {
    pub workflow: Workflow,
    pub run_id: String,
    pub input: String,
    /// Familiar names by id, for labeling replies from steps that ran together.
    pub names: HashMap<String, String>,
    pub stop: Arc<AtomicBool>,
    pub from: Resume,
}

/// Where a cast starts. A new cast starts at the first step with nothing done, a resumed one where it left off.
#[derive(Default, Debug)]
pub struct Resume {
    /// Index of the group of steps that runs first.
    group: usize,
    /// The reply that group gets, and whether it joins several replies.
    previous: Option<(String, bool)>,
    /// How many times each step's check has sent the spell to its step.
    loops: HashMap<usize, u32>,
    /// Saved replies of that group's finished steps, by step, with their history rows. These steps don't run again.
    saved: HashMap<usize, (i64, String)>,
}

/// What resuming a cast runs, so the person can confirm it.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResumePlan {
    /// The steps that run first, by index. Empty when every step already finished.
    pub steps: Vec<usize>,
    /// Those of them that started before but saved no reply, so they may have already acted.
    pub uncertain: Vec<usize>,
}

impl ResumePlan {
    /// Resuming runs uncertain steps again, so each one needs the person's go-ahead.
    pub fn confirm(&self, acknowledged: &[usize]) -> Result<(), String> {
        if self.uncertain.iter().all(|step| acknowledged.contains(step)) {
            Ok(())
        } else {
            Err("Confirm that the steps that were cut off can run again.".into())
        }
    }
}

/// Replays a stopped or failed cast's history against the steps it started with to find where it left off.
/// Refuses when the spell changed or the history doesn't fit how the spell runs.
pub fn plan_resume(
    workflow: &Workflow,
    started_with: Option<&[WorkflowStep]>,
    run: &RunDetail,
    names: &HashMap<String, String>,
) -> Result<(ResumePlan, Resume), String> {
    if run.run.state != "stopped" && run.run.state != "failed" {
        return Err("Only a stopped or failed cast can resume.".into());
    }
    let Some(started_with) = started_with else {
        return Err("This cast is from before Grimoire could resume casts. Cast the spell again instead.".into());
    };
    if started_with != workflow.steps.as_slice() {
        return Err("The spell changed after this cast started, so it can't resume. Cast it again instead.".into());
    }
    let unclear = || "This cast's history doesn't match how the spell runs, so it can't resume safely. Cast it again instead.".to_string();
    let steps = &workflow.steps;
    let groups = groups(steps);
    let mut from = Resume::default();
    let mut went: HashMap<usize, Option<usize>> = HashMap::new();
    let mut cut_off: Vec<usize> = Vec::new();
    for (position, row) in run.steps.iter().enumerate() {
        let group = groups.get(from.group).ok_or_else(unclear)?;
        if !group.contains(&row.step) || from.saved.contains_key(&row.step) || row.agent_id != steps[row.step].agent_id {
            return Err(unclear());
        }
        if row.state != "done" {
            if row.went_to.is_some() {
                return Err(unclear());
            }
            cut_off.push(row.step);
            continue;
        }
        from.saved.insert(row.step, (row.id, row.reply.clone().ok_or_else(unclear)?));
        went.insert(row.step, row.went_to);
        if from.saved.len() < group.len() {
            continue;
        }
        // Every step of the group finished, so follow the cast to its next group.
        let mut next = (from.group + 1, None);
        for index in group.clone() {
            let Some(check) = steps[index].check.as_ref().filter(|c| c.matches(&from.saved[&index].1)) else { continue };
            let count = from.loops.entry(index).or_insert(0);
            if *count >= MAX_LOOPS {
                return Err(format!(
                    "Step {}'s check already sent the spell back {MAX_LOOPS} times, so this cast can't resume. Cast it again instead.",
                    index + 1
                ));
            }
            *count += 1;
            next = (groups.iter().position(|g| g.contains(&check.go_to)).unwrap_or(groups.len()), Some((index, check.go_to)));
            break;
        }
        for i in group.clone() {
            let expected = next.1.filter(|&(from, _)| from == i).map(|(_, to)| to);
            // A quit can land between saving the last reply and recording its deterministic check.
            if went[&i] != expected && (went[&i].is_some() || position + 1 != run.steps.len()) {
                return Err(unclear());
            }
        }
        let named: Vec<(usize, &str, &str)> = group
            .clone()
            .map(|i| (i, names.get(&steps[i].agent_id).map_or("A familiar", String::as_str), from.saved[&i].1.as_str()))
            .collect();
        from.previous = Some((join_replies(&named), group.len() > 1));
        from.group = next.0;
        from.saved.clear();
        went.clear();
        cut_off.clear();
    }
    let run_next: Vec<usize> = groups.get(from.group).map(|g| g.clone().filter(|i| !from.saved.contains_key(i)).collect()).unwrap_or_default();
    let uncertain = run_next.iter().copied().filter(|i| cut_off.contains(i)).collect();
    Ok((ResumePlan { steps: run_next, uncertain }, from))
}

/// Runs a cast to the end, recording every step, and returns its final state and error.
pub async fn execute<T: Turns>(db: Arc<Db>, turns: T, mut cast: Cast, emit: Emit) -> (&'static str, Option<String>) {
    let mut last = Vec::new();
    let from = std::mem::take(&mut cast.from);
    let (state, error) = run_groups(&db, &turns, &cast, from, &emit, &mut last).await;
    let _ = workflow_runs::finish(&db, &cast.run_id, state, error.as_deref());
    emit(progress(&cast, &last, state, error.clone()));
    (state, error)
}

fn progress(cast: &Cast, range: &[usize], state: &'static str, error: Option<String>) -> WorkflowProgress {
    let steps: Vec<usize> = range.iter().map(|i| i + 1).collect();
    WorkflowProgress {
        workflow_id: cast.workflow.id.clone(),
        run_id: cast.run_id.clone(),
        step: steps.first().copied().unwrap_or(cast.workflow.steps.len()),
        total: cast.workflow.steps.len(),
        agent_id: range.first().map(|&i| cast.workflow.steps[i].agent_id.clone()),
        agents: range.iter().map(|&i| cast.workflow.steps[i].agent_id.clone()).collect(),
        steps,
        state,
        error,
    }
}

/// Runs each group of steps in turn. `last` ends up holding the steps that ran last, for the final event.
async fn run_groups<T: Turns>(
    db: &Arc<Db>,
    turns: &T,
    cast: &Cast,
    from: Resume,
    emit: &Emit,
    last: &mut Vec<usize>,
) -> (&'static str, Option<String>) {
    let steps = &cast.workflow.steps;
    let groups = groups(steps);
    let group_of = |step: usize| groups.iter().position(|g| g.contains(&step)).unwrap_or(groups.len());
    let source = format!("{}{}", crate::runtime::SPELL_SOURCE, cast.workflow.name);
    let Resume { group: mut current, mut previous, mut loops, mut saved } = from;
    while let Some(range) = groups.get(current).cloned() {
        if cast.stop.load(Ordering::SeqCst) {
            return ("stopped", None);
        }
        let indices: Vec<usize> = range.collect();
        let to_run: Vec<usize> = indices.iter().copied().filter(|i| !saved.contains_key(i)).collect();
        last.clone_from(&to_run);
        emit(progress(cast, &to_run, "running", None));
        let mut handles = Vec::new();
        for &index in &indices {
            if let Some((row, text)) = saved.remove(&index) {
                handles.push(tokio::spawn(async move { (row, TurnOutcome::Done(text)) }));
                continue;
            }
            let step = &steps[index];
            let prompt = step_prompt(&step.prompt, &cast.input, previous.as_ref().map(|p| p.0.as_str()), previous.as_ref().is_some_and(|p| p.1));
            // A step that isn't in the history must not run, or a resume could run it twice.
            let Ok(row) = workflow_runs::start_step(db, &cast.run_id, index, &step.agent_id, &prompt) else {
                handles.push(tokio::spawn(async { (0, TurnOutcome::Failed("Couldn't save the step to the cast's history.".into())) }));
                continue;
            };
            let (db, turns, emit) = (db.clone(), turns.clone(), emit.clone());
            let (agent_id, source) = (step.agent_id.clone(), source.clone());
            let running = progress(cast, &to_run, "running", None);
            handles.push(tokio::spawn(async move {
                let outcome = turns.turn(agent_id, prompt, source).await;
                let (state, reply, error) = match &outcome {
                    TurnOutcome::Done(text) => ("done", Some(text.as_str()), None),
                    TurnOutcome::Stopped => ("stopped", None, None),
                    TurnOutcome::Failed(reason) => ("failed", None, Some(reason.as_str())),
                };
                if workflow_runs::finish_step(&db, row, state, reply, error).is_err() {
                    return (row, TurnOutcome::Failed("Couldn't save this step's result. Check its effects before retrying.".into()));
                }
                emit(running);
                (row, outcome)
            }));
        }
        let mut outcomes = Vec::new();
        for handle in handles {
            outcomes.push(handle.await.unwrap_or_else(|e| (0, TurnOutcome::Failed(e.to_string()))));
        }
        let mut replies = Vec::new();
        let mut failure = None;
        let mut stopped = false;
        for (&index, (row, outcome)) in indices.iter().zip(&outcomes) {
            match outcome {
                TurnOutcome::Done(text) => replies.push((index, *row, text.as_str())),
                TurnOutcome::Stopped => stopped = true,
                TurnOutcome::Failed(reason) if failure.is_none() => {
                    let label = if indices.len() > 1 { format!("Step {}: ", index + 1) } else { String::new() };
                    failure = Some(format!("{label}{reason}"));
                }
                TurnOutcome::Failed(_) => {}
            }
        }
        if let Some(reason) = failure {
            return ("failed", Some(reason));
        }
        if stopped || cast.stop.load(Ordering::SeqCst) {
            return ("stopped", None);
        }
        let named: Vec<(usize, &str, &str)> = replies
            .iter()
            .map(|&(index, _, text)| (index, cast.names.get(&steps[index].agent_id).map_or("A familiar", String::as_str), text))
            .collect();
        previous = Some((join_replies(&named), replies.len() > 1));

        current += 1;
        for &(index, row, text) in &replies {
            let Some(check) = steps[index].check.as_ref().filter(|c| c.matches(text)) else { continue };
            let count = loops.entry(index).or_insert(0);
            if *count >= MAX_LOOPS {
                return (
                    "failed",
                    Some(format!(
                        "Step {}'s check matched again after sending the spell to step {} {MAX_LOOPS} times, so the spell stopped.",
                        index + 1,
                        check.go_to + 1
                    )),
                );
            }
            *count += 1;
            if workflow_runs::set_went_to(db, row, check.go_to).is_err() {
                return ("failed", Some("Couldn't record where the check sent this spell.".into()));
            }
            current = group_of(check.go_to);
            break;
        }
    }
    ("done", None)
}

struct Live {
    run_id: String,
    agents: Vec<String>,
    stop: Arc<AtomicBool>,
}

pub struct WorkflowRunner {
    db: Arc<Db>,
    runtime: Arc<Runtime>,
    app: AppHandle,
    running: Mutex<HashMap<String, Live>>,
}

impl WorkflowRunner {
    pub fn new(db: Arc<Db>, runtime: Arc<Runtime>, app: AppHandle) -> Arc<Self> {
        if let Err(e) = workflow_runs::close_unfinished(&db) {
            eprintln!("Couldn't close unfinished spell casts: {e}");
        }
        Arc::new(WorkflowRunner { db, runtime, app, running: Mutex::new(HashMap::new()) })
    }

    pub fn running(&self) -> Vec<String> {
        self.running.lock().map(|r| r.keys().cloned().collect()).unwrap_or_default()
    }

    /// Starts a cast and returns its run id. `ritual` names the ritual that cast it, if one did.
    pub fn start(self: &Arc<Self>, workflow_id: &str, input: String, ritual: Option<&str>) -> Result<String, String> {
        let workflow = self
            .db
            .list_workflows()?
            .into_iter()
            .find(|w| w.id == workflow_id)
            .ok_or("That spell no longer exists.")?;
        let stop = Arc::new(AtomicBool::new(false));
        let run_id = {
            let mut running = self.running.lock().map_err(|_| "workflow state poisoned")?;
            if running.contains_key(workflow_id) {
                return Err("This spell is already being cast.".into());
            }
            let run_id = workflow_runs::start(&self.db, &workflow, &input, ritual)?;
            running.insert(workflow_id.to_string(), Live { run_id: run_id.clone(), agents: Vec::new(), stop: stop.clone() });
            run_id
        };
        let names = self.db.list_agents()?.into_iter().map(|a| (a.id, a.name)).collect();
        self.spawn(Cast { workflow, run_id: run_id.clone(), input, names, stop, from: Resume::default() });
        Ok(run_id)
    }

    fn spawn(self: &Arc<Self>, cast: Cast) {
        let runner = self.clone();
        let emit: Emit = Arc::new(move |progress| runner.progress(progress));
        let (db, runtime) = (self.db.clone(), self.runtime.clone());
        tauri::async_runtime::spawn(async move { execute(db, runtime, cast, emit).await });
    }

    fn prepare_resume(&self, run_id: &str) -> Result<(ResumePlan, Cast), String> {
        let run = workflow_runs::detail(&self.db, run_id)?.ok_or("That cast is gone.")?;
        let workflow = self
            .db
            .list_workflows()?
            .into_iter()
            .find(|w| w.id == run.run.workflow_id)
            .ok_or("That spell no longer exists.")?;
        let agents = self.db.list_agents()?;
        validate(&workflow, |id| agents.iter().any(|a| a.id == id))?;
        let names = agents.into_iter().map(|a| (a.id, a.name)).collect();
        let started_with = workflow_runs::cast_steps(&self.db, run_id)?;
        let (plan, from) = plan_resume(&workflow, started_with.as_deref(), &run, &names)?;
        let stop = Arc::new(AtomicBool::new(false));
        Ok((plan, Cast { workflow, run_id: run_id.to_string(), input: run.run.input, names, stop, from }))
    }

    /// What resuming a stopped or failed cast would run, or why it can't resume.
    pub fn resume_plan(&self, run_id: &str) -> Result<ResumePlan, String> {
        self.prepare_resume(run_id).map(|(plan, _)| plan)
    }

    /// Resumes a stopped or failed cast where it left off, keeping its saved replies. `acknowledged` lists the
    /// steps the person agreed to run again although they may have already acted.
    pub fn resume(self: &Arc<Self>, run_id: &str, acknowledged: &[usize]) -> Result<(), String> {
        let cast = {
            let mut running = self.running.lock().map_err(|_| "workflow state poisoned")?;
            let (plan, cast) = self.prepare_resume(run_id)?;
            if running.contains_key(&cast.workflow.id) {
                return Err("This spell is already being cast.".into());
            }
            plan.confirm(acknowledged)?;
            if !workflow_runs::reopen(&self.db, run_id)? {
                return Err("This cast is no longer stopped or failed.".into());
            }
            running.insert(cast.workflow.id.clone(), Live { run_id: run_id.to_string(), agents: Vec::new(), stop: cast.stop.clone() });
            cast
        };
        self.spawn(cast);
        Ok(())
    }

    pub async fn stop(&self, workflow_id: &str) -> Result<(), String> {
        let agents = match self.running.lock().ok().as_ref().and_then(|r| r.get(workflow_id)) {
            Some(live) => {
                live.stop.store(true, Ordering::SeqCst);
                live.agents.clone()
            }
            None => return Ok(()),
        };
        for agent_id in agents {
            self.runtime.stop(&agent_id).await?;
        }
        Ok(())
    }

    fn progress(&self, progress: WorkflowProgress) {
        if let Ok(mut running) = self.running.lock() {
            if progress.state == "running" {
                if let Some(live) = running.get_mut(&progress.workflow_id).filter(|l| l.run_id == progress.run_id) {
                    live.agents = progress.agents.clone();
                }
            } else {
                running.remove(&progress.workflow_id);
            }
        }
        if progress.state != "running" {
            let name = self.db.list_workflows().ok().and_then(|list| list.into_iter().find(|w| w.id == progress.workflow_id)).map(|w| w.name);
            if let (Some(name), Some(agent_id)) = (name, progress.agent_id.as_deref()) {
                crate::notify::spell_ended(&self.app, &name, progress.state, progress.step, progress.total, agent_id, progress.error.as_deref());
            }
        }
        let _ = self.app.emit("workflow_progress", progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{now_ms, Access, Agent, Avatar, Provider, WorkflowStep};
    use std::time::Duration;

    fn step(agent: &str, prompt: &str) -> WorkflowStep {
        WorkflowStep { agent_id: agent.into(), prompt: prompt.into(), ..Default::default() }
    }

    fn alongside(agent: &str, prompt: &str) -> WorkflowStep {
        WorkflowStep { parallel: true, ..step(agent, prompt) }
    }

    fn check(when: CheckWhen, phrase: &str, go_to: usize) -> Option<StepCheck> {
        Some(StepCheck { when, phrase: phrase.into(), go_to })
    }

    fn workflow(steps: Vec<WorkflowStep>) -> Workflow {
        Workflow { id: "w".into(), name: "Ship".into(), steps, created_at: 0, created_by: None }
    }

    #[test]
    fn fills_placeholders_and_appends_previous_output() {
        assert_eq!(step_prompt("Research {{input}}", "solar", None, false), "Research solar");
        assert_eq!(step_prompt("Summarize: {{previous}}", "solar", Some("notes"), false), "Summarize: notes");
        assert_eq!(
            step_prompt("Write a tweet", "solar", Some("notes"), false),
            "Write a tweet\n\nResult from the previous step:\nnotes"
        );
        assert_eq!(step_prompt("First: {{previous}}", "the input", None, false), "First: the input");
        assert_eq!(step_prompt("Merge", "x", Some("a\n\nb"), true), "Merge\n\nResults from the previous steps:\na\n\nb");
    }

    #[test]
    fn validates_steps() {
        let mut workflow = workflow(vec![step("a", "go")]);
        assert!(validate(&workflow, |id| id == "a").is_ok());
        assert!(validate(&workflow, |_| false).is_err());
        workflow.steps[0].prompt = " ".into();
        assert!(validate(&workflow, |_| true).is_err());
        workflow.steps.clear();
        assert!(validate(&workflow, |_| true).is_err());
    }

    #[test]
    fn validates_parallel_steps_and_checks() {
        let ok = |steps| validate(&workflow(steps), |_| true);
        assert_eq!(ok(vec![alongside("a", "go")]).unwrap_err(), "Step 1 can't run alongside a previous step.");
        assert!(ok(vec![step("a", "go"), alongside("b", "go")]).is_ok());

        let checked = |c: Option<StepCheck>| vec![step("a", "write"), alongside("c", "art"), WorkflowStep { check: c, ..step("b", "review") }];
        assert!(ok(checked(check(CheckWhen::Lacks, "APPROVED", 0))).is_ok());
        assert!(ok(checked(check(CheckWhen::Lacks, "APPROVED", 2))).is_ok(), "a check may retry its own step");
        assert!(ok(checked(check(CheckWhen::Lacks, "APPROVED", 3))).unwrap_err().contains("doesn't exist"));
        assert!(ok(checked(check(CheckWhen::Lacks, " ", 0))).unwrap_err().contains("needs a phrase"));
        assert!(ok(checked(check(CheckWhen::Lacks, "APPROVED", 1))).unwrap_err().contains("can't go to step 2"));
    }

    #[test]
    fn groups_steps_that_run_alongside() {
        let steps = vec![step("a", "1"), step("b", "2"), alongside("c", "3"), alongside("a", "4"), step("d", "5")];
        assert_eq!(groups(&steps), vec![0..1, 1..4, 4..5]);
        assert_eq!(join_replies(&[(0, "Ada", "only")]), "only");
        assert_eq!(
            join_replies(&[(1, "Ada", "one "), (2, "Bo", "two"), (3, "Ada", "three")]),
            "Ada (step 2) replied:\none\n\nBo replied:\ntwo\n\nAda (step 4) replied:\nthree"
        );
    }

    #[test]
    fn checks_match_ignoring_case() {
        let lacks = StepCheck { when: CheckWhen::Lacks, phrase: "approved".into(), go_to: 0 };
        assert!(lacks.matches("Needs work"));
        assert!(!lacks.matches("APPROVED, ship it"));
        let contains = StepCheck { when: CheckWhen::Contains, ..lacks };
        assert!(contains.matches("Approved"));
    }

    #[test]
    fn old_steps_still_load() {
        let steps: Vec<WorkflowStep> = serde_json::from_str(r#"[{"agentId":"a","prompt":"Research {{input}}"}]"#).unwrap();
        assert_eq!(steps, vec![step("a", "Research {{input}}")]);
        assert_eq!(groups(&steps), vec![0..1]);
    }

    /// Answers each prompt from a script keyed by familiar, and records what each familiar was sent.
    #[derive(Clone, Default)]
    struct Fake {
        sent: Arc<Mutex<Vec<(String, String)>>>,
        replies: Arc<Mutex<HashMap<String, Vec<TurnOutcome>>>>,
        delay: HashMap<String, u64>,
    }

    impl Fake {
        fn replies(self, agent: &str, outcomes: Vec<TurnOutcome>) -> Self {
            self.replies.lock().unwrap().insert(agent.into(), outcomes);
            self
        }
    }

    impl Turns for Fake {
        fn turn(&self, agent_id: String, prompt: String, _source: String) -> impl Future<Output = TurnOutcome> + Send + 'static {
            let fake = self.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(*fake.delay.get(&agent_id).unwrap_or(&0))).await;
                fake.sent.lock().unwrap().push((agent_id.clone(), prompt));
                let mut replies = fake.replies.lock().unwrap();
                let queue = replies.entry(agent_id.clone()).or_default();
                if queue.is_empty() {
                    TurnOutcome::Done(format!("{agent_id} done"))
                } else {
                    queue.remove(0)
                }
            }
        }
    }

    fn agent(id: &str, name: &str) -> Agent {
        Agent {
            id: id.into(),
            name: name.into(),
            provider: Provider::Claude,
            model: None,
            workspace: "/tmp".into(),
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

    struct Setup {
        db: Arc<Db>,
        events: Arc<Mutex<Vec<WorkflowProgress>>>,
    }

    fn setup(steps: Vec<WorkflowStep>) -> (Setup, Cast, Emit) {
        let db = Arc::new(Db::open_in_memory().unwrap());
        for (id, name) in [("w", "Writer"), ("e", "Editor"), ("r", "Researcher"), ("a", "Artist")] {
            db.insert_agent(&agent(id, name)).unwrap();
        }
        let workflow = save(&db, None, "Post", steps, None).unwrap();
        let run_id = workflow_runs::start(&db, &workflow, "otters", None).unwrap();
        let names = db.list_agents().unwrap().into_iter().map(|a| (a.id, a.name)).collect();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let emit: Emit = Arc::new(move |p| sink.lock().unwrap().push(p));
        let cast = Cast { workflow, run_id, input: "otters".into(), names, stop: Arc::new(AtomicBool::new(false)), from: Resume::default() };
        (Setup { db, events }, cast, emit)
    }

    fn done(text: &str) -> TurnOutcome {
        TurnOutcome::Done(text.into())
    }

    #[tokio::test]
    async fn records_every_step_of_a_cast() {
        let (s, cast, emit) = setup(vec![step("r", "Research {{input}}"), step("w", "Write it up")]);
        let run_id = cast.run_id.clone();
        let fake = Fake::default().replies("r", vec![done("Otters hold hands.")]);
        assert_eq!(execute(s.db.clone(), fake, cast, emit).await, ("done", None));

        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!(run.run.state, "done");
        assert_eq!(run.run.input, "otters");
        assert!(run.run.ended_at.is_some());
        let sent: Vec<(usize, &str, &str, Option<&str>)> =
            run.steps.iter().map(|s| (s.step, s.agent_id.as_str(), s.prompt.as_str(), s.reply.as_deref())).collect();
        assert_eq!(
            sent,
            vec![
                (0, "r", "Research otters", Some("Otters hold hands.")),
                (1, "w", "Write it up\n\nResult from the previous step:\nOtters hold hands.", Some("w done")),
            ]
        );
        assert!(run.steps.iter().all(|s| s.state == "done" && s.ended_at.is_some()));
        let events = s.events.lock().unwrap();
        assert_eq!(events.first().unwrap().steps, vec![1]);
        assert_eq!(events.last().unwrap().state, "done");
        assert!(events.iter().all(|e| e.run_id == run_id));
    }

    #[tokio::test]
    async fn parallel_steps_start_together_and_the_next_step_gets_every_reply() {
        let (s, cast, emit) = setup(vec![
            step("r", "Research {{input}}"),
            step("w", "Write about {{previous}}"),
            alongside("a", "Draw it"),
            step("e", "Combine"),
        ]);
        let run_id = cast.run_id.clone();
        let mut fake = Fake::default().replies("w", vec![done("A post.")]).replies("a", vec![done("A sketch.")]);
        // The artist starts first but finishes last, so the join waits for both.
        fake.delay.insert("w".into(), 5);
        fake.delay.insert("a".into(), 30);
        assert_eq!(execute(s.db.clone(), fake.clone(), cast, emit).await.0, "done");

        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent[1], ("w".into(), "Write about r done".into()));
        assert_eq!(sent[2], ("a".into(), "Draw it\n\nResult from the previous step:\nr done".into()));
        assert_eq!(
            sent[3],
            ("e".into(), "Combine\n\nResults from the previous steps:\nWriter replied:\nA post.\n\nArtist replied:\nA sketch.".into())
        );
        let events = s.events.lock().unwrap();
        assert!(events.iter().any(|e| e.steps == vec![2, 3]));
        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!(run.steps.iter().map(|s| s.step).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn a_check_sends_the_spell_back_until_the_reply_passes() {
        let review = WorkflowStep { check: check(CheckWhen::Lacks, "approved", 0), ..step("e", "Review") };
        let (s, cast, emit) = setup(vec![step("w", "Write about {{input}}"), review, step("r", "Publish")]);
        let run_id = cast.run_id.clone();
        let fake = Fake::default()
            .replies("w", vec![done("Draft 1"), done("Draft 2")])
            .replies("e", vec![done("Too long."), done("Approved.")]);
        assert_eq!(execute(s.db.clone(), fake.clone(), cast, emit).await, ("done", None));

        let sent = fake.sent.lock().unwrap().clone();
        let order: Vec<&str> = sent.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(order, vec!["w", "e", "w", "e", "r"]);
        // The writer's second turn gets the editor's notes as its previous reply.
        assert_eq!(sent[2].1, "Write about otters\n\nResult from the previous step:\nToo long.");
        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!(run.steps.iter().map(|s| s.went_to).collect::<Vec<_>>(), vec![None, Some(0), None, None, None]);
    }

    #[tokio::test]
    async fn a_check_loops_at_most_three_times() {
        let review = WorkflowStep { check: check(CheckWhen::Contains, "redo", 0), ..step("e", "Review") };
        let (s, cast, emit) = setup(vec![step("w", "Write"), review]);
        let run_id = cast.run_id.clone();
        let fake = Fake::default().replies("e", vec![done("Redo"); 10]);
        let (state, error) = execute(s.db.clone(), fake.clone(), cast, emit).await;
        assert_eq!(state, "failed");
        assert_eq!(
            error.as_deref(),
            Some("Step 2's check matched again after sending the spell to step 1 3 times, so the spell stopped.")
        );
        assert_eq!(fake.sent.lock().unwrap().len(), 8, "the first pass plus three loops of two steps");
        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!(run.run.state, "failed");
        assert_eq!(run.run.error, error);
    }

    #[tokio::test]
    async fn a_failed_or_stopped_step_ends_the_cast() {
        let (s, cast, emit) = setup(vec![step("r", "Research"), alongside("a", "Draw"), step("w", "Write")]);
        let run_id = cast.run_id.clone();
        let fake = Fake::default().replies("a", vec![TurnOutcome::Failed("Out of credits.".into())]);
        assert_eq!(execute(s.db.clone(), fake.clone(), cast, emit).await, ("failed", Some("Step 2: Out of credits.".into())));
        assert_eq!(fake.sent.lock().unwrap().len(), 2);
        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!(run.steps[1].state, "failed");
        assert_eq!(run.steps[1].error.as_deref(), Some("Out of credits."));
        // The last event names the steps the cast ended on.
        let last = s.events.lock().unwrap().last().cloned().unwrap();
        assert_eq!((last.state, last.steps), ("failed", vec![1, 2]));

        let (s, cast, emit) = setup(vec![step("r", "Research"), step("w", "Write")]);
        cast.stop.store(true, Ordering::SeqCst);
        assert_eq!(execute(s.db.clone(), Fake::default(), cast, emit).await, ("stopped", None));
    }

    fn names(db: &Db) -> HashMap<String, String> {
        db.list_agents().unwrap().into_iter().map(|a| (a.id, a.name)).collect()
    }

    /// Plans a resume from the cast's saved history and the spell as it is now, the way the runner does.
    fn plan_of(s: &Setup, run_id: &str) -> Result<(ResumePlan, Resume), String> {
        let run = workflow_runs::detail(&s.db, run_id).unwrap().unwrap();
        let workflow = s.db.list_workflows().unwrap().into_iter().find(|w| w.id == run.run.workflow_id).unwrap();
        let started_with = workflow_runs::cast_steps(&s.db, run_id).unwrap();
        plan_resume(&workflow, started_with.as_deref(), &run, &names(&s.db))
    }

    async fn resume(s: &Setup, workflow: &Workflow, run_id: &str, turns: Fake, acknowledged: &[usize]) -> Result<(&'static str, Option<String>), String> {
        let (plan, from) = plan_of(s, run_id)?;
        plan.confirm(acknowledged)?;
        assert!(workflow_runs::reopen(&s.db, run_id).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let cast = Cast { workflow: workflow.clone(), run_id: run_id.into(), input: "otters".into(), names: names(&s.db), stop, from };
        Ok(execute(s.db.clone(), turns, cast, Arc::new(|_| {})).await)
    }

    #[tokio::test]
    async fn resuming_a_failed_cast_reruns_only_the_unfinished_step() {
        let (s, cast, emit) = setup(vec![step("r", "Research {{input}}"), step("w", "Write"), alongside("a", "Draw"), step("e", "Combine")]);
        let (workflow, run_id) = (cast.workflow.clone(), cast.run_id.clone());
        let mut fake = Fake::default()
            .replies("w", vec![done("A post.")])
            .replies("a", vec![TurnOutcome::Failed("Out of credits.".into()), done("A sketch.")]);
        fake.delay.insert("a".into(), 10);
        assert_eq!(execute(s.db.clone(), fake.clone(), cast, emit).await.0, "failed");

        let (plan, _) = plan_of(&s, &run_id).unwrap();
        assert_eq!(plan, ResumePlan { steps: vec![2], uncertain: vec![2] });
        assert!(resume(&s, &workflow, &run_id, fake.clone(), &[]).await.unwrap_err().contains("Confirm"));
        assert_eq!(resume(&s, &workflow, &run_id, fake.clone(), &[2]).await.unwrap(), ("done", None));

        let sent = fake.sent.lock().unwrap().clone();
        assert_eq!(sent.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(), vec!["r", "w", "a", "a", "e"], "the writer's finished step doesn't run again");
        assert_eq!(sent[4].1, "Combine\n\nResults from the previous steps:\nWriter replied:\nA post.\n\nArtist replied:\nA sketch.");
        let run = workflow_runs::detail(&s.db, &run_id).unwrap().unwrap();
        assert_eq!((run.run.state.as_str(), run.run.input.as_str(), run.run.error), ("done", "otters", None));
        let rows: Vec<(usize, &str)> = run.steps.iter().map(|s| (s.step, s.state.as_str())).collect();
        assert_eq!(rows, vec![(0, "done"), (1, "done"), (2, "failed"), (2, "done"), (3, "done")]);
        assert!(plan_of(&s, &run_id).unwrap_err().contains("Only a stopped or failed cast"));
    }

    #[tokio::test]
    async fn a_cast_cut_off_by_a_restart_resumes_where_it_left_off() {
        // The app quit while step 2 was waiting for a reply.
        let (s, cast, _) = setup(vec![step("r", "Research {{input}}"), step("w", "Write")]);
        let (workflow, run_id) = (cast.workflow.clone(), cast.run_id.clone());
        let row = workflow_runs::start_step(&s.db, &run_id, 0, "r", "Research otters").unwrap();
        workflow_runs::finish_step(&s.db, row, "done", Some("Otters hold hands."), None).unwrap();
        workflow_runs::start_step(&s.db, &run_id, 1, "w", "Write\n\nResult from the previous step:\nOtters hold hands.").unwrap();
        workflow_runs::close_unfinished(&s.db).unwrap();

        let (plan, _) = plan_of(&s, &run_id).unwrap();
        assert_eq!(plan, ResumePlan { steps: vec![1], uncertain: vec![1] });
        assert!(plan.confirm(&[]).is_err());
        let fake = Fake::default();
        assert_eq!(resume(&s, &workflow, &run_id, fake.clone(), &[1]).await.unwrap(), ("done", None));
        assert_eq!(*fake.sent.lock().unwrap(), vec![("w".to_string(), "Write\n\nResult from the previous step:\nOtters hold hands.".to_string())]);

        // The app quit between steps, so nothing was cut off and no confirmation is needed.
        let (s, cast, _) = setup(vec![step("r", "Research {{input}}"), step("w", "Write")]);
        let (workflow, run_id) = (cast.workflow.clone(), cast.run_id.clone());
        let row = workflow_runs::start_step(&s.db, &run_id, 0, "r", "Research otters").unwrap();
        workflow_runs::finish_step(&s.db, row, "done", Some("Notes."), None).unwrap();
        workflow_runs::close_unfinished(&s.db).unwrap();
        assert_eq!(plan_of(&s, &run_id).unwrap().0, ResumePlan { steps: vec![1], uncertain: vec![] });
        assert_eq!(resume(&s, &workflow, &run_id, Fake::default(), &[]).await.unwrap(), ("done", None));
    }

    #[tokio::test]
    async fn resume_applies_a_check_interrupted_after_the_reply_was_saved() {
        let review = WorkflowStep { check: check(CheckWhen::Lacks, "approved", 2), ..step("e", "Review") };
        let (s, cast, _) = setup(vec![review, step("r", "Publish"), step("w", "Revise")]);
        let row = workflow_runs::start_step(&s.db, &cast.run_id, 0, "e", "Review").unwrap();
        workflow_runs::finish_step(&s.db, row, "done", Some("Please revise."), None).unwrap();
        workflow_runs::close_unfinished(&s.db).unwrap();
        let (plan, _) = plan_of(&s, &cast.run_id).unwrap();
        assert_eq!(plan.steps, [2]);
        assert!(plan.uncertain.is_empty());
    }

    #[tokio::test]
    async fn a_resumed_cast_keeps_counting_its_loops() {
        let review = WorkflowStep { check: check(CheckWhen::Contains, "redo", 0), ..step("e", "Review") };
        let (s, cast, emit) = setup(vec![step("w", "Write"), review]);
        let (workflow, run_id) = (cast.workflow.clone(), cast.run_id.clone());
        let fake = Fake::default().replies("w", vec![done("Draft 1"), TurnOutcome::Stopped]).replies("e", vec![done("Redo"); 10]);
        assert_eq!(execute(s.db.clone(), fake.clone(), cast, emit).await.0, "stopped");

        let (plan, from) = plan_of(&s, &run_id).unwrap();
        assert_eq!(plan, ResumePlan { steps: vec![0], uncertain: vec![0] });
        assert_eq!(from.loops, HashMap::from([(1, 1)]));
        let (state, error) = resume(&s, &workflow, &run_id, fake.clone(), &[0]).await.unwrap();
        assert_eq!(state, "failed");
        assert!(error.unwrap().contains("3 times"));
        assert_eq!(fake.sent.lock().unwrap().len(), 9, "three turns before the resume, then two loops and the last review");
        // The loop limit ended it, so resuming again would only hit the limit.
        assert!(plan_of(&s, &run_id).unwrap_err().contains("already sent the spell back 3 times"));
    }

    #[tokio::test]
    async fn resuming_refuses_changed_spells_and_unclear_history() {
        let (s, cast, emit) = setup(vec![step("r", "Research"), step("w", "Write")]);
        let (workflow, run_id) = (cast.workflow.clone(), cast.run_id.clone());
        assert!(plan_of(&s, &run_id).unwrap_err().contains("Only a stopped or failed cast"), "a running cast can't resume");
        let fake = Fake::default().replies("w", vec![TurnOutcome::Failed("Offline.".into())]);
        assert_eq!(execute(s.db.clone(), fake, cast, emit).await.0, "failed");
        assert!(plan_of(&s, &run_id).is_ok());

        let set = |sql: &str| s.db.with(|c| c.execute(sql, rusqlite::params![run_id])).unwrap();
        set("UPDATE workflow_run_steps SET step = 1, agent_id = 'w' WHERE run_id = ?1 AND step = 0");
        assert!(plan_of(&s, &run_id).unwrap_err().contains("doesn't match how the spell runs"));
        set("UPDATE workflow_run_steps SET step = 0, agent_id = 'r' WHERE id = (SELECT MIN(id) FROM workflow_run_steps WHERE run_id = ?1)");
        assert!(plan_of(&s, &run_id).is_ok());

        save(&s.db, Some(&workflow.id), "Post", vec![step("r", "Research"), step("w", "Write it short")], None).unwrap();
        assert!(plan_of(&s, &run_id).unwrap_err().contains("The spell changed"));
        set("UPDATE workflow_runs SET steps = NULL WHERE id = ?1");
        assert!(plan_of(&s, &run_id).unwrap_err().contains("from before Grimoire could resume"));
    }
}
