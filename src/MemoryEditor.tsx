import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, isTextOnly, onEvent, onMountAsync, relativeTime, type Agent, type Coven, type Message } from "./api";
import { CheckIcon, MemoryIcon, PlusIcon, TrashIcon } from "./icons";
import {
  ENTRY_LIMIT,
  entriesSize,
  entryChanged,
  entryLabel,
  entryProblem,
  lastUpdated,
  MEMORY_KINDS,
  MEMORY_LIMIT,
  TOTAL_MEMORY_LIMIT,
  memoryChanges,
  memoryUsage,
  ruleText,
  type EditedEntry,
  type Memory,
  type MemoryEntry,
  type MemoryKind,
  type MemoryScope,
} from "./memory";
import { Segmented, Sheet, Toggle } from "./ui";
import { settingsOf, type CheckInStatus } from "./checkins";
import "./memory.css";

/** An entry being edited. `key` tells rows apart. */
interface Row extends EditedEntry {
  key: number;
  kind: MemoryKind;
}

let nextKey = 0;
const toRow = (entry: MemoryEntry): Row => ({ key: nextKey++, saved: entry, kind: entry.kind, project: entry.project ?? "", text: entry.text });

/**
 * Loads a memory and keeps an edited copy of its entries. A change a familiar makes while it's open
 * shows up, unless the user has started editing; saving then keeps the familiar's change, since it
 * sends only the entries the user changed and the ones they deleted. With no id yet (a coven being
 * created) it starts empty.
 */
export function createMemory(scope: MemoryScope, id: () => string | null) {
  const [saved, setSaved] = createSignal<Memory | null>(null);
  const [rows, setRows] = createSignal<Row[]>([]);
  const [deleted, setDeleted] = createSignal<string[]>([]);
  const [error, setError] = createSignal("");
  const dirty = () => deleted().length > 0 || rows().some(entryChanged);
  const rulesFull = () => entriesSize(rows().filter((row) => row.kind === "rule")) > MEMORY_LIMIT;
  const reset = (memory: Memory) => {
    setSaved(memory);
    setRows(memory.entries.map(toRow));
    setDeleted([]);
  };
  let generation = 0;
  let owner: string | null = null;
  const load = async () => {
    const request = ++generation;
    const current = id();
    if (!current) return;
    try {
      const memory = await api.getMemory(scope, current);
      if (request !== generation || current !== id()) return;
      setError("");
      if (dirty()) setSaved(memory);
      else reset(memory);
    } catch (err) {
      if (request === generation && current === id()) setError(errorText(err));
    }
  };
  onMountAsync(async (keep) => {
    keep(await onEvent("memory_changed", () => void load()));
  });
  createEffect(id, (current) => {
    owner = current;
    setSaved(null);
    setRows([]);
    setDeleted([]);
    setError("");
    void load();
  });
  const update = (key: number, change: Partial<Row>) => setRows((list) => list.map((r) => (r.key === key ? { ...r, ...change } : r)));
  return {
    scope,
    id,
    load,
    saved,
    rows,
    error,
    dirty,
    add: (kind: MemoryKind) => setRows((list) => [...list, { key: nextKey++, kind, project: "", text: "" }]),
    update,
    remove: (key: number) => {
      const id = rows().find((r) => r.key === key)?.saved?.id;
      if (id) setDeleted((ids) => [...ids, id]);
      setRows((list) => list.filter((r) => r.key !== key));
    },
    usage: () => memoryUsage(entriesSize(rows()), saved()?.limit ?? (scope === "personal" ? MEMORY_LIMIT : TOTAL_MEMORY_LIMIT)),
    /** Whether every entry would pass the backend's checks. */
    rulesFull,
    valid: () => rows().every((r) => !entryProblem(r, saved()?.entryLimit ?? ENTRY_LIMIT)) && !rulesFull(),
    /** Saves the edits, to `target` when the owner was only just created. */
    save: async (target = owner) => {
      if (!target || owner !== id() || (owner && target !== owner)) throw new Error("The memory owner changed. Reopen memory and try again.");
      const { entries, removed } = memoryChanges(rows(), deleted());
      const saved = await api.saveMemory(scope, target, entries, removed);
      if (target === id()) reset(saved);
    },
  };
}

export type MemoryState = ReturnType<typeof createMemory>;

function EntryRow(props: { row: Row; memory: MemoryState; agents: Agent[] }) {
  const problem = () => (props.row.text || props.row.saved ? entryProblem(props.row, props.memory.saved()?.entryLimit ?? ENTRY_LIMIT) : null);
  return (
    <li class="memory-entry">
      <textarea
        class="memory-entry-text"
        ref={(el) => { if (!props.row.saved && !props.row.text) requestAnimationFrame(() => el.focus()); }}
        rows={2}
        spellcheck={false}
        value={props.row.text}
        aria-label="Entry"
        aria-invalid={problem() ? "true" : "false"}
        placeholder={props.row.kind === "rule" ? "Always answer in British English" : props.row.kind === "fact" ? "Lives in Lisbon" : "The staging deploy runs on Fridays"}
        onInput={(e) => props.memory.update(props.row.key, { text: e.currentTarget.value })}
      />
      <div class="memory-entry-meta">
        <Show when={props.memory.scope !== "personal"}>
          <select aria-label="Kind" value={props.row.kind} onChange={(e) => props.memory.update(props.row.key, { kind: e.currentTarget.value as MemoryKind })}>
            <option value="rule">Rule</option>
            <option value="fact">Fact</option>
            <option value="project">Project</option>
          </select>
        </Show>
        <Show when={props.row.kind === "project"}>
          <input
            class="memory-entry-project"
            aria-label="Project"
            maxlength={60}
            placeholder="Project name"
            value={props.row.project}
            onInput={(e) => props.memory.update(props.row.key, { project: e.currentTarget.value })}
          />
        </Show>
        <span class="memory-entry-date">{props.row.saved ? entryLabel(props.row.saved, props.agents) : "New"}</span>
        <span class="spacer" />
        <Show when={problem()}>{(why) => <span class="memory-entry-problem">{why()}</span>}</Show>
        <button type="button" class="mini-button" aria-label="Delete entry" title="Delete entry" onClick={() => props.memory.remove(props.row.key)}>
          <TrashIcon />
        </button>
      </div>
    </li>
  );
}

/** The memory's entries in Rules, Facts, and Projects, with its size against the limit and who last changed it. */
export function MemoryField(props: { memory: MemoryState; agents: Agent[]; label: string; hint: string }) {
  const usage = () => props.memory.usage();
  return (
    <div class="field memory-field">
      <span>{props.label}</span>
      <p class="hint">{props.hint}</p>
      <Show when={props.memory} keyed>{(memory) => <LearningActivity memory={memory} agents={props.agents} />}</Show>
      <For each={props.memory.scope === "personal" ? MEMORY_KINDS.slice(0, 1) : MEMORY_KINDS}>
        {(section) => {
          const rows = () => props.memory.rows().filter((r) => r.kind === section.kind);
          return (
            <section class="memory-section" aria-label={section.title}>
              <header class="memory-section-head">
                <h2>{props.memory.scope === "personal" ? "Preferences" : section.title}</h2>
                <button type="button" class="ghost memory-add" onClick={() => props.memory.add(section.kind)}>
                  <PlusIcon />
                  Add
                </button>
              </header>
              <Show when={rows().length} fallback={<p class="hint">{props.memory.scope === "personal" ? "No shared preferences yet." : section.empty}</p>}>
                <ul class="memory-entries">
                  <For each={rows()} keyed={(r: Row) => r.key}>
                    {(row) => <EntryRow row={row()} memory={props.memory} agents={props.agents} />}
                  </For>
                </ul>
              </Show>
            </section>
          );
        }}
      </For>
      <Show when={props.memory.rulesFull()}><p class="error-box" role="alert">Rules can use up to 16 KB. Shorten a rule or move details into a project note.</p></Show>
      <span class="memory-meta">
        <span>{props.memory.saved() ? lastUpdated(props.memory.saved()!, props.agents) : "Nothing saved yet"}</span>
        <span class={["memory-usage", { danger: usage().over }]}>{usage().label}</span>
      </span>
    </div>
  );
}

function LearningActivity(props: { memory: MemoryState; agents: Agent[] }) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [notice, setNotice] = createSignal("");
  const disabled = () => busy() || props.memory.dirty();
  const run = async (action: (id: string) => Promise<unknown>, message: string) => {
    const id = props.memory.id();
    if (!id || disabled()) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await action(id);
      await props.memory.load();
      setNotice(message);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <For each={props.memory.saved()?.proposals}>
        {(skill) => (
          <details class="memory-review">
            <summary>{skill.previous ? "Suggested update" : "Suggested skill"} · {skill.name}</summary>
            <p>{skill.description}</p>
            <p class="hint">From {skill.chat || "an earlier chat"}. {skill.previous ? "Updating this skill affects everyone who uses it." : "Saving enables this skill for this familiar."}</p>
            <Show when={skill.previous}>
              {(previous) => (
                <>
                  <details><summary>Current instructions</summary><pre>{previous()}</pre></details>
                  <strong class="memory-proposed">Proposed instructions</strong>
                </>
              )}
            </Show>
            <pre>{skill.body}</pre>
            <div class="form-actions">
              <button type="button" class="ghost" disabled={disabled()} onClick={() => void run((id) => api.decideSkill(id, skill.id, false), "Suggestion dismissed.")}>Dismiss</button>
              <button type="button" class="primary" disabled={disabled()} onClick={() => void run((id) => api.decideSkill(id, skill.id, true), "Skill saved.")}>
                {skill.previous ? "Approve update" : "Save skill"}
              </button>
            </div>
          </details>
        )}
      </For>
      <Show when={props.memory.saved()?.changes.length}>
        <details class="memory-review">
          <summary>Recent changes ({props.memory.saved()?.changes.length})</summary>
          <For each={props.memory.saved()?.changes}>
            {(change) => (
              <div class="memory-change">
                <div>
                  <span class="hint">{props.agents.find((a) => a.id === change.agent)?.name ?? "Deleted familiar"} · {relativeTime(change.at)}{change.chat && " · " + change.chat}</span>
                  <For each={change.before}>{(entry) => <p><del>{entry.text}</del></p>}</For>
                  <For each={change.after}>{(entry) => <p>{entry.text}</p>}</For>
                </div>
                <button type="button" class="ghost" disabled={disabled()} onClick={() => void run((id) => api.undoLearning(props.memory.scope, id, change.id), "Change undone.")}>Undo</button>
              </div>
            )}
          </For>
        </details>
      </Show>
      <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
      <Show when={notice()}><p class="hint" role="status">{notice()}</p></Show>
    </>
  );
}

function ReviewSwitch(props: { agent: Agent }) {
  const [status, setStatus] = createSignal<CheckInStatus | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const load = async () => {
    try {
      setStatus(await api.getCheckins(props.agent.id));
    } catch (err) {
      setError(errorText(err));
    }
  };
  onMountAsync(async (keep) => {
    keep(await onEvent("checkins_changed", () => void load()));
    await load();
  });
  const toggle = async (reviewChats: boolean) => {
    setBusy(true);
    setError("");
    try {
      const current = await api.getCheckins(props.agent.id);
      setStatus(await api.saveCheckins(props.agent.id, { ...settingsOf(current), reviewChats }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <div class="memory-change">
        <div class="list-main">
          <span class="list-title">Review chats automatically</span>
          <span class="list-sub">After 4 new messages from you, a review can run when you start a new chat, pause for 15 minutes or reach 20 turns. Reviews use model credits. You approve suggested skills.</span>
        </div>
        <Toggle label="Review chats automatically" checked={status()?.reviewChats ?? false} disabled={!status() || busy()} onChange={(next) => void toggle(next)} />
      </div>
      <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
    </>
  );
}

/** The Memory sheet a familiar's chat header opens. */
export function MemorySheet(props: { agent: Agent; agents: Agent[]; covens: Coven[]; onClose: () => void }) {
  const [scope, setScope] = createSignal<MemoryScope>("familiar");
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const coven = () => props.covens.find((c) => c.id === props.agent.covenId);
  createEffect(() => coven()?.id, (id) => {
    if (!id && scope() === "coven") setScope("familiar");
  });
  const mine = createMemory("familiar", () => props.agent.id);
  const group = createMemory("coven", () => coven()?.id ?? null);
  const personal = createMemory("personal", () => "preferences");
  const memory = () => scope() === "personal" ? personal : scope() === "coven" ? group : mine;
  const options = (): { value: MemoryScope; label: string; disabled: boolean }[] => {
    const option = (value: MemoryScope, label: string) => ({ value, label, disabled: value !== scope() && (saving() || memory().dirty()) });
    return [option("familiar", "Private"), ...(coven() ? [option("coven", "Coven")] : []), option("personal", "All familiars")];
  };
  const submit = async (e: Event) => {
    e.preventDefault();
    if (!memory().dirty() || saving() || memory().usage().over || !memory().valid()) return;
    setSaving(true);
    setError("");
    try {
      await memory().save();
      props.onClose();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };
  return (
    <Sheet label={`${props.agent.name}'s memory`} wide onClose={props.onClose}>
      <form class="wf-form" onSubmit={submit}>
        <h1>{props.agent.name}'s memory</h1>
        <Segmented label="Who can use this memory" value={scope()} options={options()} onChange={(next) => { setError(""); setScope(next); }} />
        <Show when={scope() === "familiar" && !props.agent.host && !isTextOnly(props.agent.provider)}>
          <ReviewSwitch agent={props.agent} />
        </Show>
        <Show when={memory().saved()} fallback={<Show when={!memory().error()}><p class="hint" role="status">Loading memory...</p></Show>}>
          <MemoryField
            memory={memory()}
            agents={props.agents}
            label={scope() === "personal" ? "Shared preferences" : scope() === "coven" ? coven()?.name ?? "Coven" : "Private memory"}
            hint={scope() === "personal" ? "Only you can edit these rules. All familiars managed on this Mac receive them, including those using remote models."
              : scope() === "coven" ? "Members of this coven share these rules, facts and project notes."
              : "Only " + props.agent.name + " gets these notes. New chats start with the rules. Relevant facts and project notes come up as you talk."}
          />
        </Show>
        <Show when={error() || memory().error()}>
          <p class="error-box" role="alert">{error() || memory().error()}</p>
        </Show>
        <div class="form-actions">
          <span class="spacer" />
          <button type="button" class="ghost" onClick={props.onClose}>{memory().dirty() ? "Cancel" : "Close"}</button>
          <button class="primary" type="submit" disabled={saving() || !memory().dirty() || memory().usage().over || !memory().valid()}>
            {scope() === "personal" ? "Save for all" : scope() === "coven" ? "Save for coven" : "Save memory"}
          </button>
        </div>
      </form>
    </Sheet>
  );
}

/** "Make this a rule" on a chat message: saves its text as a rule in the familiar's memory. */
export function RuleButton(props: { message: Message }) {
  const [state, setState] = createSignal<"idle" | "saved" | string>("idle");
  let timer: number | undefined;
  onCleanup(() => clearTimeout(timer));
  const save = async () => {
    try {
      await api.addMemory("familiar", props.message.agentId, "rule", null, ruleText(props.message.text));
      setState("saved");
    } catch (err) {
      setState(errorText(err));
    }
    clearTimeout(timer);
    timer = window.setTimeout(() => setState("idle"), 2500);
  };
  const label = () => (state() === "idle" ? "Make this a rule" : state() === "saved" ? "Saved as a rule" : state());
  return (
    <button type="button" class="mini-button" aria-label={label()} title={label()} onClick={() => void save()}>
      {state() === "saved" ? <CheckIcon /> : <MemoryIcon />}
    </button>
  );
}
