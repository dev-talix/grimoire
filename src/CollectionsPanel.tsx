import { createMemo, createSignal, For, Show } from "solid-js";
import { listen } from "@tauri-apps/api/event";
import { api, createFetch, describeSchedule, errorText, onEvent, onMountAsync, type Access, type Agent, type Provider } from "./api";
import { randomAvatar } from "./avatar";
import { AgentSelect, Page, Segmented, Sheet, Toggle } from "./ui";
import {
  CHANGED,
  categories,
  collections,
  contents,
  editProblem,
  fromEdit,
  installedFrom,
  matchesSearch,
  toEdit,
  type Edit,
  type FamiliarTemplate,
  type Installed,
  type Origin,
  type Overview,
  type Row,
  type Warning,
} from "./collections";
import "./templates.css";
import "./skills.css";
import "./collections.css";

/** What the review sheet shows: a template to install, or a familiar to share. */
type Review =
  | { mode: "install"; template: FamiliarTemplate; origin: Origin; proposalId: string | null; from: string; notes: string[]; warnings: Warning[] }
  | { mode: "share"; template: FamiliarTemplate; from: string; notes: string[]; warnings: Warning[] };

/**
 * Familiar templates: the ones bundled with Grimoire, ones familiars proposed in chat, and shared
 * files. Everything opens in a review where the person edits it before anything is created or saved.
 */
export default function CollectionsPanel(props: { agents: Agent[]; onChanged: () => void }) {
  const [overview, setOverview] = createSignal<Overview | null>(null);
  const [error, setError] = createSignal("");
  const [query, setQuery] = createSignal("");
  const [category, setCategory] = createSignal("");
  const [review, setReview] = createSignal<Review | null>(null);
  const [done, setDone] = createSignal<{ title: string; notes: string[]; examples: string[] } | null>(null);
  const [busy, setBusy] = createSignal(false);
  const local = createMemo(() => props.agents.filter((a) => !a.host && !a.home));
  const [shareId, setShareId] = createSignal("");

  const load = () => collections.overview().then(setOverview, (e) => setError(errorText(e)));
  onMountAsync(async (keep) => {
    keep(await listen(CHANGED, () => void load()));
    keep(await onEvent("agents_changed", () => void load()));
    await load();
  });

  const run = async (action: () => Promise<unknown>) => {
    setError("");
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const templates = () => overview()?.templates ?? [];
  const shown = () => templates().filter((t) => (!category() || t.category === category()) && matchesSearch(t, query()));
  const open = (template: FamiliarTemplate) =>
    setReview({ mode: "install", template, origin: "bundled", proposalId: null, from: "A template that comes with Grimoire.", notes: [], warnings: [] });
  const importFile = () =>
    run(async () => {
      const picked = await collections.importFile();
      if (picked)
        setReview({ mode: "install", template: picked.template, origin: "file", proposalId: null, from: `From ${picked.file}. Someone else wrote this file. Read every part before you create the familiar.`, notes: picked.notes, warnings: picked.warnings });
    });
  const share = () =>
    run(async () => {
      const id = shareId() || local()[0]?.id;
      if (!id) return;
      const draft = await collections.shareDraft(id);
      setReview({ mode: "share", template: draft.template, from: "Only what's ticked goes in the file. Facts, chats, workspace, and sign-ins never do.", notes: draft.notes, warnings: draft.warnings });
    });
  const dismiss = (id: string) => run(() => collections.dismiss(id));

  const installed = (result: Installed, examples: string[]) => {
    setReview(null);
    setDone({ title: `Created ${result.name}. Its rituals are off until you turn them on in Rituals.`, notes: result.notes, examples });
    props.onChanged();
  };

  return (
    <Page title="Marketplace">
      <div class="settings collections">
        <p class="settings-detail">
          Start a familiar from a template, from one a familiar proposed in chat, or from a file someone shared. You review and edit everything first. Rituals come in
          turned off, and connectors are only added when you tick them.
        </p>
        <Show when={error()}>
          <p class="error-box settings-error" role="alert">
            {error()}
          </p>
        </Show>
        <Show when={done()}>
          {(d) => (
            <div class="collections-done" role="status">
              <p>{d().title}</p>
              <For each={d().notes}>{(note) => <p class="template-warn">{note}</p>}</For>
              <Show when={d().examples.length}>
                <p class="hint">Try asking:</p>
                <ul class="collections-examples">
                  <For each={d().examples}>{(example) => <li>{example}</li>}</For>
                </ul>
              </Show>
              <button type="button" class="ghost small" onClick={() => setDone(null)}>
                Dismiss
              </button>
            </div>
          )}
        </Show>

        <Show when={overview()?.proposals.length}>
          <h2 class="section-title">Proposed in chat</h2>
          <div class="list">
            <For each={overview()?.proposals ?? []}>
              {(p) => (
                <div class="list-row">
                  <div class="list-main">
                    <span class="list-title">{p.template.name}</span>
                    <span class="list-sub">
                      Proposed by {p.agentName}. {p.template.summary}
                    </span>
                    <Show when={p.warnings.length}>
                      <span class="list-sub template-warn">Has {p.warnings.length === 1 ? "something" : `${p.warnings.length} things`} to check.</span>
                    </Show>
                  </div>
                  <div class="list-actions">
                    <button
                      type="button"
                      class="ghost small"
                      disabled={busy()}
                      onClick={() =>
                        setReview({ mode: "install", template: p.template, origin: "proposal", proposalId: p.id, from: `${p.agentName} proposed this in chat. Change anything before you create it.`, notes: [], warnings: p.warnings })
                      }
                    >
                      Review
                    </button>
                    <button type="button" class="ghost small danger" disabled={busy()} onClick={() => void dismiss(p.id)}>
                      Dismiss
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        <h2 class="section-title">Templates</h2>
        <div class="collections-filters">
          <input class="template-search" type="search" placeholder="Search templates" aria-label="Search templates" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
          <select aria-label="Category" value={category()} onChange={(e) => setCategory(e.currentTarget.value)}>
            <option value="">All categories</option>
            <For each={categories(templates())}>{(c) => <option value={c}>{c}</option>}</For>
          </select>
        </div>
        <Show when={overview()} fallback={<p class="hint">Loading templates...</p>}>
          <ul class="list template-list collections-list">
            <For each={shown()} fallback={<li class="list-row"><p class="hint">No templates match.</p></li>}>
              {(t) => {
                const made = () => installedFrom(t.id, overview()?.installs ?? [], props.agents);
                return (
                  <li>
                    <button type="button" class="list-row template-card" disabled={busy()} onClick={() => open(t)}>
                      <div class="list-main">
                        <div class="list-title">{t.name}</div>
                        <p class="list-sub">{t.summary}</p>
                        <p class="list-sub">
                          {contents(t)}
                          <Show when={made().length}>. You have {made().join(", ")}</Show>
                        </p>
                      </div>
                      <span class="import-tag">{t.category}</span>
                    </button>
                  </li>
                );
              }}
            </For>
          </ul>
        </Show>

        <h2 class="section-title">Share and import</h2>
        <p class="hint">A familiar file holds one familiar's rules, skills, rituals, suggested connectors, and example prompts. It stays on this Mac until you send it to someone.</p>
        <div class="collections-share">
          <Show when={local().length} fallback={<p class="hint">Make a familiar on this Mac to share it.</p>}>
            <AgentSelect agents={local()} value={shareId() || local()[0]?.id || ""} onChange={setShareId} label="Familiar to share" />
            <button type="button" class="ghost" disabled={busy()} onClick={() => void share()}>
              Share as a file...
            </button>
          </Show>
          <span class="spacer" />
          <button type="button" class="ghost" disabled={busy()} onClick={() => void importFile()}>
            Import a familiar file...
          </button>
        </div>
      </div>

      <Show when={review()}>
        {(r) => (
          <Sheet label={r().mode === "share" ? "Share a familiar" : "Review a familiar"} wide onClose={() => setReview(null)}>
            <TemplateReview
              review={r()}
              onCancel={() => setReview(null)}
              onInstalled={installed}
              onSaved={(path) => {
                setReview(null);
                setDone({ title: `Saved ${path}. Send the file to whoever you want to share it with.`, notes: [], examples: [] });
              }}
            />
          </Sheet>
        )}
      </Show>
    </Page>
  );
}

function TemplateReview(props: { review: Review; onCancel: () => void; onInstalled: (result: Installed, examples: string[]) => void; onSaved: (path: string) => void }) {
  const sharing = props.review.mode === "share";
  const base = props.review.template;
  const [edit, setEdit] = createSignal<Edit>(toEdit(base, sharing));
  // Codex by default: its workspace access is an OS sandbox, the tightest fit for text someone else wrote.
  const [provider, setProvider] = createSignal<Provider>("codex");
  const [access, setAccess] = createSignal<Access>("workspace");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const catalog = createFetch(() => null, api.connectorCatalog);
  const connectorName = (id: string) => catalog()?.find((e) => e.id === id);
  const problem = () => editProblem(edit());
  let added = 0;

  const change = <K extends "instructions" | "skills" | "rituals" | "connectors" | "examples">(key: K, id: string, next: (row: Edit[K][number]) => Edit[K][number]) =>
    setEdit((e) => ({ ...e, [key]: (e[key] as Row<unknown>[]).map((r) => (r.id === id ? next(r as Edit[K][number]) : r)) }));
  const include = (key: "instructions" | "skills" | "rituals" | "connectors" | "examples", id: string, on: boolean) => change(key, id, (r) => ({ ...r, include: on }));
  const addLine = (key: "instructions" | "examples") => setEdit((e) => ({ ...e, [key]: [...e[key], { id: `new${added++}`, include: true, value: "" }] }));

  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      const template = fromEdit(edit(), base);
      const r = props.review;
      if (r.mode === "share") {
        const path = await collections.shareSave(template);
        if (path) props.onSaved(path);
      } else {
        const result = await collections.install({ template, provider: provider(), access: access(), avatar: base.avatar ?? randomAvatar(), origin: r.origin, proposalId: r.proposalId });
        props.onInstalled(result, template.examples);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form class="wf-form template-review" onSubmit={submit}>
      <h1>{sharing ? `Share ${base.name}` : `Review ${base.name}`}</h1>
      <p class="hint">{props.review.from}</p>
      <Show when={props.review.warnings.length || props.review.notes.length}>
        <ul class="collections-notes">
          <For each={props.review.warnings}>{(w) => <li class={w.secret ? "template-warn" : undefined}>{w.text}</li>}</For>
          <For each={props.review.notes}>{(note) => <li>{note}</li>}</For>
        </ul>
      </Show>

      <div class="form-grid">
        <label class="field">
          <span>Name</span>
          <input value={edit().name} onInput={(e) => setEdit((s) => ({ ...s, name: e.currentTarget.value }))} required maxlength={60} />
        </label>
        <Show
          when={sharing}
          fallback={
            <div class="field">
              <span>Provider</span>
              <Segmented
                label="Provider"
                value={provider()}
                options={[
                  { value: "codex", label: "Codex" },
                  { value: "claude", label: "Claude" },
                ]}
                onChange={setProvider}
              />
            </div>
          }
        >
          <label class="field">
            <span>Category</span>
            <input value={edit().category} onInput={(e) => setEdit((s) => ({ ...s, category: e.currentTarget.value }))} maxlength={40} placeholder="Productivity" />
          </label>
        </Show>
      </div>
      <Show when={sharing} fallback={<Show when={base.summary}><p class="list-sub">{base.summary}</p></Show>}>
        <label class="field">
          <span>Summary</span>
          <input value={edit().summary} onInput={(e) => setEdit((s) => ({ ...s, summary: e.currentTarget.value }))} maxlength={300} placeholder="What it does, in one sentence." />
        </label>
      </Show>

      <Show when={!sharing}>
        <div class="list">
          <div class="list-row">
            <div class="list-main">
              <div class="list-title">Full access</div>
              <p class="list-sub">
                {provider() === "codex" ? "Off keeps it in Codex's workspace sandbox." : "Off limits Claude's file edits to its workspace."} Turn it on only if you trust every
                instruction below.
              </p>
            </div>
            <Toggle label="Full access" checked={access() === "full"} onChange={(on) => setAccess(on ? "full" : "workspace")} />
          </div>
        </div>
      </Show>

      <section>
        <h2 class="section-title">Instructions</h2>
        <p class="hint">Each becomes a rule in the familiar's memory, which it reads at the start of every chat.</p>
        <ul class="list template-rows">
          <For each={edit().instructions.map((r) => r.id)}>
            {(id) => {
              const row = () => edit().instructions.find((r) => r.id === id)!;
              return (
                <li class={["list-row template-row", { off: !row().include }]}>
                  <input type="checkbox" checked={row().include} aria-label="Include" onChange={(e) => include("instructions", id, e.currentTarget.checked)} />
                  <div class="list-main">
                    <textarea rows={2} value={row().value} aria-label="Instruction" onInput={(e) => change("instructions", id, (r) => ({ ...r, value: e.currentTarget.value }))} />
                    <Show when={row().value.trim().length > 1000}>
                      <span class="template-warn">{row().value.trim().length} of 1000 characters</span>
                    </Show>
                  </div>
                </li>
              );
            }}
          </For>
        </ul>
        <button type="button" class="ghost small" onClick={() => addLine("instructions")}>
          Add an instruction
        </button>
      </section>

      <Show when={edit().skills.length}>
        <section>
          <h2 class="section-title">Skills</h2>
          <p class="hint">Each becomes a skill turned on for this familiar only.</p>
          <ul class="list template-rows">
            <For each={edit().skills.map((r) => r.id)}>
              {(id) => {
                const row = () => edit().skills.find((r) => r.id === id)!;
                const set = (part: Partial<Row<FamiliarTemplate["skills"][number]>["value"]>) => change("skills", id, (r) => ({ ...r, value: { ...r.value, ...part } }));
                return (
                  <li class={["list-row template-row", { off: !row().include }]}>
                    <input type="checkbox" checked={row().include} aria-label="Include" onChange={(e) => include("skills", id, e.currentTarget.checked)} />
                    <div class="list-main">
                      <input class="template-ritual-name template-skill-name" value={row().value.name} maxlength={64} aria-label="Skill name" spellcheck={false} onInput={(e) => set({ name: e.currentTarget.value })} />
                      <input class="template-ritual-name template-skill-description" value={row().value.description} maxlength={1024} aria-label="Skill description" onInput={(e) => set({ description: e.currentTarget.value })} />
                      <textarea rows={4} value={row().value.body} aria-label="Skill instructions" onInput={(e) => set({ body: e.currentTarget.value })} />
                    </div>
                  </li>
                );
              }}
            </For>
          </ul>
        </section>
      </Show>

      <Show when={edit().rituals.length}>
        <section>
          <h2 class="section-title">Rituals</h2>
          <p class="hint">{sharing ? "They arrive turned off for whoever imports the file." : "They come in turned off. Turn each on in Rituals once its schedule looks right."}</p>
          <ul class="list template-rows">
            <For each={edit().rituals.map((r) => r.id)}>
              {(id) => {
                const row = () => edit().rituals.find((r) => r.id === id)!;
                return (
                  <li class={["list-row template-row", { off: !row().include }]}>
                    <input type="checkbox" checked={row().include} aria-label="Include" onChange={(e) => include("rituals", id, e.currentTarget.checked)} />
                    <div class="list-main">
                      <input class="template-ritual-name" value={row().value.name} maxlength={60} aria-label="Ritual name" onInput={(e) => change("rituals", id, (r) => ({ ...r, value: { ...r.value, name: e.currentTarget.value } }))} />
                      <textarea rows={2} value={row().value.prompt} aria-label="Ritual prompt" onInput={(e) => change("rituals", id, (r) => ({ ...r, value: { ...r.value, prompt: e.currentTarget.value } }))} />
                      <p class="list-sub">{describeSchedule(row().value.schedule)}.</p>
                    </div>
                  </li>
                );
              }}
            </For>
          </ul>
        </section>
      </Show>

      <Show when={edit().connectors.length}>
        <section>
          <h2 class="section-title">Connectors</h2>
          <p class="hint">
            {sharing
              ? "Ticked ones are suggested to whoever imports the file. Your sign-ins never go in it."
              : "Ticked ones are added and turned on for this familiar. Sign in to each in Settings, under Connectors."}
          </p>
          <ul class="list template-rows">
            <For each={edit().connectors.map((r) => r.id)}>
              {(id) => {
                const row = () => edit().connectors.find((r) => r.id === id)!;
                const entry = () => connectorName(row().value);
                return (
                  <li class={["list-row template-row", { off: !row().include }]}>
                    <input type="checkbox" checked={row().include} aria-label={`Connect ${entry()?.name ?? row().value}`} onChange={(e) => include("connectors", id, e.currentTarget.checked)} />
                    <div class="list-main">
                      <span class="list-title">{entry()?.name ?? row().value}</span>
                      <Show when={entry()}>{(found) => <span class="list-sub">{found().description}</span>}</Show>
                    </div>
                  </li>
                );
              }}
            </For>
          </ul>
        </section>
      </Show>

      <section>
        <h2 class="section-title">Example prompts</h2>
        <p class="hint">Shown after the familiar is created, as things to try first.</p>
        <ul class="list template-rows">
          <For each={edit().examples.map((r) => r.id)}>
            {(id) => {
              const row = () => edit().examples.find((r) => r.id === id)!;
              return (
                <li class={["list-row template-row", { off: !row().include }]}>
                  <input type="checkbox" checked={row().include} aria-label="Include" onChange={(e) => include("examples", id, e.currentTarget.checked)} />
                  <div class="list-main">
                    <input class="template-ritual-name collections-example" value={row().value} maxlength={300} aria-label="Example prompt" onInput={(e) => change("examples", id, (r) => ({ ...r, value: e.currentTarget.value }))} />
                  </div>
                </li>
              );
            }}
          </For>
        </ul>
        <button type="button" class="ghost small" onClick={() => addLine("examples")}>
          Add an example
        </button>
      </section>

      <Show when={error() || problem()}>
        <p class="error-box" role="alert">
          {error() || problem()}
        </p>
      </Show>
      <div class="form-actions">
        <span class="spacer" />
        <button type="button" class="ghost" onClick={props.onCancel}>
          Cancel
        </button>
        <button class="primary" type="submit" disabled={busy() || problem() !== null}>
          {busy() ? (sharing ? "Saving..." : "Creating...") : sharing ? "Save file..." : "Create familiar"}
        </button>
      </div>
    </form>
  );
}
