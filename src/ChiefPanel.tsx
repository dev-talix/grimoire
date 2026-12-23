import { listen } from "@tauri-apps/api/event";
import { createSignal, For, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import { errorText, onMountAsync, relativeTime, type Agent } from "./api";
import {
  AUTONOMY,
  CHIEF_CHANGED,
  chiefApi,
  eligibleChiefs,
  eligibleWorkers,
  isActive,
  MAX_HANDOFFS,
  originLabel,
  RUN_STATUS,
  sameSettings,
  scopeLines,
  settingsFrom,
  TASK_STATUS,
  type ChiefOverview,
  type ChiefRun,
  type ChiefSettings,
} from "./chief";
import { EmptyState, Page, Segmented } from "./ui";
import "./chief.css";

/** Pick a chief of staff, set what it may do on its own, hand it goals, and follow each goal's handoffs. */
export default function ChiefPanel(props: { agents: Agent[]; onOpenAgent: (id: string) => void }) {
  const [overview, setOverview] = createSignal<ChiefOverview | null>(null);
  const [draft, setDraft] = createSignal<ChiefSettings>(settingsFrom(null));
  const [goal, setGoal] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");

  const apply = (next: ChiefOverview, resetDraft: boolean) => {
    const before = overview();
    setOverview(next);
    // Keep unsaved edits unless the saved settings changed underneath them.
    if (resetDraft || !before || sameSettings(draft(), settingsFrom(before.config))) setDraft(settingsFrom(next.config));
  };
  const reload = () => chiefApi.overview().then((next) => apply(next, false), (e) => setError(errorText(e)));
  onMountAsync(async (keep) => {
    keep(await listen(CHIEF_CHANGED, () => void reload()));
    keep(await listen("agents_changed", () => void reload()));
    await reload();
  });

  const act = async (run: () => Promise<ChiefOverview>, resetDraft: boolean) => {
    setBusy(true);
    setError("");
    try {
      apply(await run(), resetDraft);
      return true;
    } catch (e) {
      setError(errorText(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const config = () => overview()?.config ?? null;
  const name = (id: string) => props.agents.find((a) => a.id === id)?.name ?? "a deleted familiar";
  const dirty = () => !sameSettings(draft(), settingsFrom(config()));
  const workers = () => eligibleWorkers(props.agents, draft().agentId);
  const edit = (change: Partial<ChiefSettings>) => setDraft({ ...draft(), ...change });
  const toggleWorker = (id: string) => {
    const now = draft().workers;
    edit({ workers: now.includes(id) ? now.filter((w) => w !== id) : [...now, id] });
  };
  const pickChief = (id: string) => edit({ agentId: id || null, workers: draft().workers.filter((w) => w !== id) });
  const start = async () => {
    if (await act(() => chiefApi.start(goal()), false)) setGoal("");
  };

  return (
    <Page title="Chief of staff">
      <div class="chief">
        <section class="chief-scope" aria-label="What the chief of staff can do">
          <Show
            when={config()}
            fallback={
              <p>
                Pick a familiar to take goals for you. It checks who's free and what they're good at, hands pieces to the familiars you allow,
                checks what comes back, and gives you one reply.
              </p>
            }
          >
            {(c) => (
              <ul>
                <For each={scopeLines(c(), props.agents)}>{(line) => <li>{line}</li>}</For>
              </ul>
            )}
          </Show>
        </section>

        <h2 class="section-title">Settings</h2>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Chief of staff</div>
              <p class="settings-detail">It needs Grimoire's tools, so it must run on this Mac with a provider that has them.</p>
            </div>
            <select class="permissions-mode" aria-label="Chief of staff" value={draft().agentId ?? ""} onChange={(e) => pickChief(e.currentTarget.value)}>
              <option value="">Nobody</option>
              <For each={eligibleChiefs(props.agents)}>{(a) => <option value={a.id}>{a.name}</option>}</For>
            </select>
          </div>
          <Show when={draft().agentId}>
            <div class="list-row settings-row chief-stack">
              <div class="list-main">
                <div class="list-title">Autonomy</div>
                <p class="settings-detail">{AUTONOMY.find((o) => o.value === draft().autonomy)?.about}</p>
              </div>
              <Segmented label="Autonomy" value={draft().autonomy} options={AUTONOMY} onChange={(autonomy) => edit({ autonomy })} />
            </div>
            <div class="list-row settings-row chief-stack">
              <div class="list-main">
                <div class="list-title">Familiars it can use</div>
                <p class="settings-detail">It can't reach anyone else, and each one keeps its own access.</p>
              </div>
              <Show when={workers().length > 0} fallback={<p class="hint">Make another familiar on this Mac first.</p>}>
                <div class="chief-workers">
                  <For each={workers()}>
                    {(a) => (
                      <label class={["chief-worker", { on: draft().workers.includes(a.id) }]}>
                        <input type="checkbox" checked={draft().workers.includes(a.id)} onChange={() => toggleWorker(a.id)} />
                        <BotAvatar avatar={a.avatar} size={22} alive={false} />
                        <span>{a.name}</span>
                      </label>
                    )}
                  </For>
                </div>
              </Show>
            </div>
            <div class="list-row settings-row">
              <div class="list-main">
                <div class="list-title">Handoffs per goal</div>
                <p class="settings-detail">The most tasks it can hand out for one goal.</p>
              </div>
              <input
                class="chief-cap"
                type="number"
                min="1"
                max={MAX_HANDOFFS}
                aria-label="Handoffs per goal"
                value={draft().maxHandoffs}
                onChange={(e) => edit({ maxHandoffs: Math.min(MAX_HANDOFFS, Math.max(1, Math.round(Number(e.currentTarget.value) || 1))) })}
              />
            </div>
          </Show>
        </div>
        <div class="chief-save">
          <p class="hint">Saving a change stops goals still in progress, since they started under the old settings.</p>
          <button class="ghost" disabled={!dirty() || busy()} onClick={() => setDraft(settingsFrom(config()))}>
            Discard
          </button>
          <button class="primary" disabled={!dirty() || busy()} onClick={() => void act(() => chiefApi.saveSettings(draft()), true)}>
            Save
          </button>
        </div>

        <Show when={config()}>
          {(c) => (
            <>
              <h2 class="section-title">New goal</h2>
              <div class="chief-goal">
                <textarea
                  rows={3}
                  aria-label="Goal for the chief of staff"
                  placeholder="What should get done?"
                  value={goal()}
                  onInput={(e) => setGoal(e.currentTarget.value)}
                />
                <div class="chief-goal-foot">
                  <span class="hint">It goes to {name(c().agentId)}'s chat. Other familiars can route goals to it too.</span>
                  <button class="primary" disabled={busy() || !goal().trim()} onClick={() => void start()}>
                    Hand it over
                  </button>
                </div>
              </div>
            </>
          )}
        </Show>

        <Show when={error()}>
          <p class="error-box" role="alert">
            {error()}
          </p>
        </Show>

        <h2 class="section-title">Goals</h2>
        <Show
          when={(overview()?.runs.length ?? 0) > 0}
          fallback={
            <Show when={overview()}>
              <EmptyState title="No goals yet" body="Goals you hand the chief of staff show up here with each handoff, its check, and the final reply." />
            </Show>
          }
        >
          <div class="list">
            <For each={overview()?.runs ?? []}>{(run) => <RunRow run={run} name={name} agents={props.agents} onOpenAgent={props.onOpenAgent} onStop={(id) => void act(() => chiefApi.cancel(id), false)} />}</For>
          </div>
        </Show>
      </div>
    </Page>
  );
}

function RunRow(props: { run: ChiefRun; agents: Agent[]; name: (id: string) => string; onOpenAgent: (id: string) => void; onStop: (id: string) => void }) {
  const [open, setOpen] = createSignal(false);
  const run = () => props.run;
  return (
    <div class="chief-run">
      <div class="chief-run-head">
        <button class="ghost small chief-familiar" onClick={() => props.onOpenAgent(run().chiefId)}>
          {props.name(run().chiefId)}
        </button>
        <span class="chief-meta">
          {originLabel(run().origin, props.agents)} · {relativeTime(run().createdAt)}
        </span>
        <span class="spacer" />
        <span class={["chief-status", run().status]}>{RUN_STATUS[run().status]}</span>
      </div>
      <p class="chief-run-goal">{run().goal}</p>
      <Show when={run().tasks.length > 0}>
        <ul class="chief-tasks">
          <For each={run().tasks}>
            {(t) => (
              <li>
                <button class="ghost small chief-familiar" onClick={() => props.onOpenAgent(t.workerId)}>
                  {t.workerName}
                </button>
                <span class="chief-task-text" title={t.task}>
                  {t.task}
                </span>
                <span class={["chief-status", t.status]}>{TASK_STATUS[t.status]}</span>
                <Show when={t.verdict}>
                  {(v) => (
                    <span class={["chief-verdict", v()]} title={t.checkNote ?? ""}>
                      {v() === "pass" ? "Checked" : "Check failed"}
                    </span>
                  )}
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={run().reply}>{(reply) => <div class="chief-reply">{reply()}</div>}</Show>
      <Show when={run().note}>{(note) => <p class="hint">{note()}</p>}</Show>
      <div class="chief-run-foot">
        <Show when={run().events.length > 0}>
          <button class="ghost small" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
            {open() ? "Hide progress" : `Progress (${run().events.length})`}
          </button>
        </Show>
        <Show when={isActive(run())}>
          <button class="ghost small" onClick={() => props.onStop(run().id)}>
            Stop goal
          </button>
        </Show>
      </div>
      <Show when={open()}>
        <ol class="chief-events">
          <For each={run().events}>
            {(e) => (
              <li>
                <span class="chief-meta">{relativeTime(e.at)}</span> {e.text}
              </li>
            )}
          </For>
        </ol>
      </Show>
    </div>
  );
}
