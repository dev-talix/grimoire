import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createSignal, For, onSettled, Show } from "solid-js";
import { errorText, onMountAsync, type Agent } from "./api";
import BotAvatar from "./BotAvatar";
import {
  clockTime,
  localFamiliars,
  newestFirst,
  PERMISSIONS,
  sessionText,
  type ComputerFrame,
  type ComputerOverview,
  type SettingsPane,
} from "./computer";
import { Toggle } from "./ui";
import "./computer.css";

/** How often the panel checks on a session and refreshes the live view while one is on. */
const WATCH_MS = 1500;

/**
 * Computer control: which familiars may control this Mac, the macOS permissions it needs, and the
 * session under way, with a live view of the screen, what the familiar did, and Take over and Stop.
 */
export default function ComputerPanel(props: { agents: Agent[] }) {
  const [overview, setOverview] = createSignal<ComputerOverview | null>(null);
  const [frame, setFrame] = createSignal<ComputerFrame | null>(null);
  const [error, setError] = createSignal("");
  const [watchError, setWatchError] = createSignal("");
  const [busy, setBusy] = createSignal(false);

  const session = () => overview()?.session ?? null;
  const familiars = () => localFamiliars(props.agents);
  const agentFor = (id: string) => props.agents.find((a) => a.id === id);

  const refresh = () => invoke<ComputerOverview>("computer_status").then(setOverview, (e) => setError(errorText(e)));
  const run = async (action: () => Promise<ComputerOverview>) => {
    setError("");
    setBusy(true);
    try {
      setOverview(await action());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const setEnabled = (agentId: string, enabled: boolean) => run(() => invoke("computer_set_enabled", { agentId, enabled }));
  const control = (person: boolean) => run(() => invoke("computer_control", { person }));
  const stop = () => run(() => invoke("computer_stop"));
  const openSettings = (pane: SettingsPane) => invoke("computer_open_settings", { pane }).catch((e) => setError(errorText(e)));

  onMountAsync(async (keep) => {
    keep(await listen("computer_changed", () => void refresh()));
  });
  onSettled(() => {
    void refresh();
    // The person comes back from System Settings: show what they allowed.
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    // Status catches a session that ended from idling; the live view follows the familiar.
    const timer = setInterval(() => {
      const current = session();
      if (!current) {
        if (frame()) setFrame(null);
        return;
      }
      void refresh();
      if (current.asking || current.person || document.hidden) {
        setFrame(null);
        return;
      }
      invoke<ComputerFrame | null>("computer_frame").then(
        (f) => {
          if (session()?.startedAt === current.startedAt && !session()?.person) setFrame(f);
          setWatchError("");
        },
        (e) => setWatchError(errorText(e)),
      );
    }, WATCH_MS);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  });

  return (
    <div class="computer">
      <p class="hint settings-footnote computer-intro">
        A familiar you turn on here can see your screen, open apps, click, type, and press keys. Each turn needs your approval. Only one familiar can control your Mac at a time.
      </p>

      <Show when={session()}>
        {(s) => (
          <div class={["computer-session", { yours: s().person }]} role="status">
            <div class="computer-session-head">
              <Show when={agentFor(s().agentId)}>{(agent) => <BotAvatar avatar={agent().avatar} size={28} working={!s().asking && !s().person} />}</Show>
              <div class="list-main">
                <span class="list-title">{sessionText(s())}</span>
                <Show when={!s().asking}>
                  <span class="list-sub">Since {clockTime(s().startedAt)}. It ends after 10 minutes without an action.</span>
                </Show>
              </div>
              <Show when={!s().asking}>
                <div class="computer-actions">
                  <button type="button" class="ghost small" disabled={busy()} onClick={() => control(!s().person)}>
                    {s().person ? "Hand back" : "Take over"}
                  </button>
                  <button type="button" class="ghost small" disabled={busy()} onClick={stop}>
                    Stop
                  </button>
                </div>
              </Show>
            </div>
            <Show when={!s().asking}>
              <div class="computer-view">
                <Show when={!s().person && frame()} fallback={<div class="computer-placeholder">{s().person ? "Screen sharing paused" : watchError() || "Waiting for the screen…"}</div>}>
                  {(f) => <img src={`data:image/jpeg;base64,${f().data}`} alt={`What ${s().name} sees`} draggable={false} />}
                </Show>
              </div>
              <Show when={s().log.length > 0} fallback={<p class="computer-empty">No actions yet.</p>}>
                <ol class="computer-log" aria-label={`What ${s().name} did`}>
                  <For each={newestFirst(s().log)}>
                    {(entry) => (
                      <li class={{ failed: !entry.ok }}>
                        <time>{clockTime(entry.at)}</time>
                        <span>{entry.text}</span>
                      </li>
                    )}
                  </For>
                </ol>
              </Show>
            </Show>
          </div>
        )}
      </Show>

      <Show when={overview()}>
        {(o) => (
          <>
            <div class="list">
              <For each={PERMISSIONS}>
                {(p) => (
                  <div class="list-row">
                    <div class="list-main">
                      <span class="list-title">{p.name}</span>
                      <span class="list-sub">{p.why}</span>
                    </div>
                    <Show when={!o().permissions[p.key]} fallback={<span class="computer-allowed">Allowed</span>}>
                      <button type="button" class="ghost small" onClick={() => openSettings(p.pane)}>
                        Open System Settings
                      </button>
                    </Show>
                  </div>
                )}
              </For>
            </div>
            <p class="hint settings-footnote">
              Grimoire never changes these for you. Allow Grimoire in Privacy & Security, then come back. macOS asks about System Events the first time a
              familiar reads an app.
            </p>

            <h2 class="section-title">Familiars</h2>
            <div class="list">
              <For each={familiars()} fallback={<div class="list-row computer-none">Add a familiar with tools, like a Claude or Codex one, on this Mac to use computer control.</div>}>
                {(agent) => (
                  <div class="list-row">
                    <BotAvatar avatar={agent.avatar} size={26} />
                    <div class="list-main">
                      <span class="list-title">{agent.name}</span>
                      <span class="list-sub">{o().enabled.includes(agent.id) ? "Can ask to control this Mac" : "Off"}</span>
                    </div>
                    <Toggle
                      label={`Let ${agent.name} control this Mac`}
                      checked={o().enabled.includes(agent.id)}
                      disabled={busy()}
                      onChange={(on) => void setEnabled(agent.id, on)}
                    />
                  </div>
                )}
              </For>
            </div>
            <p class="hint settings-footnote">
              Only in a familiar's own chat. It can't click or type into Grimoire, or act while an approval waits for you. Turning a familiar off stops it at
              once. The tools appear on the next turn.
            </p>
          </>
        )}
      </Show>

      <Show when={error()}>
        <p class="error-box settings-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  );
}
