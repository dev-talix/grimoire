import { listen } from "@tauri-apps/api/event";
import { createSignal, For, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import { api, errorText, onMountAsync, relativeTime, type Agent, type Mission, type MissionJob } from "./api";
import type { ChatIntent } from "./Chat";
import { canClear, canRetry, isEmpty, jobNote, STATE_LABELS, summary } from "./mission";

/**
 * What runs, waits, or stopped short in familiars' chats and spells, kept across restarts. Every action
 * here is the person's: nothing runs again on its own, and a retry only puts the message back in the
 * composer to send.
 */
export default function MissionControl(props: {
  agents: Agent[];
  now: number;
  onOpenChat: (intent: ChatIntent) => void;
  onOpenSpells: () => void;
}) {
  const [mission, setMission] = createSignal<Mission>();
  const [error, setError] = createSignal("");
  const load = () => api.missionControl().then(setMission, (e) => setError(errorText(e)));

  onMountAsync(async (keep) => {
    await load();
    const stops = await Promise.all(["jobs_changed", "workflow_progress", "workflows_changed"].map((name) => listen(name, () => void load())));
    stops.forEach(keep);
  });

  const agent = (id: string) => props.agents.find((a) => a.id === id);
  const run = (action: () => Promise<unknown>) => {
    setError("");
    action().catch((e) => setError(errorText(e)));
  };
  const open = (job: MissionJob, draft?: string) =>
    props.onOpenChat({ agentId: job.agentId, chatId: job.chatId, messageId: job.messageId, draft });
  const retry = (job: MissionJob) => open(job, job.text);
  const clearable = () => mission()?.jobs.filter(canClear).length ?? 0;
  const when = (job: MissionJob) => relativeTime(job.endedAt ?? job.startedAt ?? job.queuedAt, props.now);

  return (
    <Show when={!isEmpty(mission()) || error()}>
      <section class="mission" aria-label="Mission control">
        <div class="mission-head">
          <h2 class="section-title">Mission control</h2>
          <Show when={clearable() > 1}>
            <button class="ghost small" onClick={() => run(() => api.clearJobs())}>
              Clear stopped
            </button>
          </Show>
        </div>
        <Show when={error()}>
          <p class="error-box" role="alert">{error()}</p>
        </Show>
        <div class="list">
          <For each={mission()?.jobs ?? []}>
            {(job) => {
              const who = () => agent(job.agentId);
              const note = () => jobNote(job);
              return (
                <div class="list-row mission-row" data-state={job.state} style={{ "--agent": who()?.avatar.color }}>
                  <Show when={who()}>{(a) => <BotAvatar avatar={a().avatar} size={28} />}</Show>
                  <span class="list-main">
                    <span class="list-title">
                      {who()?.name ?? "A familiar"}
                      <span class="mission-state">{STATE_LABELS[job.state]}</span>
                    </span>
                    <span class="list-sub" title={job.text}>
                      <Show when={job.source}>{(source) => <>{source()} · </>}</Show>
                      {summary(job.text)}
                      <Show when={!job.currentChat && job.chatTitle}> · in {job.chatTitle}</Show>
                    </span>
                    <Show when={note()}>{(text) => <span class="mission-note">{text()}</span>}</Show>
                  </span>
                  <span class="home-meta">
                    <span>{when(job)}</span>
                  </span>
                  <span class="mission-actions">
                    <Show when={job.state === "running"}>
                      <button class="ghost small" onClick={() => run(() => api.stopTurn(job.agentId))}>
                        Stop
                      </button>
                    </Show>
                    <Show when={canRetry(job)}>
                      <button class="ghost small" title="Put the message back in the chat's composer to review and send" onClick={() => retry(job)}>
                        Retry
                      </button>
                    </Show>
                    <button class="ghost small" onClick={() => open(job)}>
                      Open
                    </button>
                    <Show when={canClear(job)}>
                      <button class="ghost small" onClick={() => run(() => api.clearJobs(job.messageId))}>
                        Clear
                      </button>
                    </Show>
                  </span>
                </div>
              );
            }}
          </For>
          <For each={mission()?.casts ?? []}>
            {(cast) => (
              <div class="list-row mission-row" data-state={cast.state === "running" ? "running" : "interrupted"}>
                <span class="list-main">
                  <span class="list-title">
                    {cast.name}
                    <span class="mission-state">{cast.state === "running" ? "Casting" : "Cut off"}</span>
                  </span>
                  <span class="list-sub">
                    {cast.state === "running" ? "Spell cast in progress." : "Grimoire closed during this cast. Resume it from Spells, where each step shows what already ran."}
                  </span>
                </span>
                <span class="home-meta">
                  <span>{relativeTime(cast.endedAt ?? cast.startedAt, props.now)}</span>
                </span>
                <span class="mission-actions">
                  <button class="ghost small" onClick={props.onOpenSpells}>
                    Open spells
                  </button>
                </span>
              </div>
            )}
          </For>
        </div>
      </section>
    </Show>
  );
}
