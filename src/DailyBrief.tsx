import { createSignal, For, Show } from "solid-js";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { mailbox } from "./mailbox";
import { api, errorText, onMountAsync } from "./api";
import { briefStatus, canRetry, completed, remainingEvents, daily, sourceIds, sources, type Journal, type Source } from "./daily";
import { CheckIcon, ChevronIcon, ClockIcon, CloseIcon, GearIcon, RefreshIcon, ScrollIcon, TrashIcon } from "./icons";
import { Sheet, Toggle } from "./ui";
import type { SettingsSection } from "./SettingsPage";
import "./daily.css";

const actions: Partial<Record<Source, string>> = {
  gmail: "Read in Gmail",
  slack: "View mention",
  github: "Review changes",
  linear: "View issue",
  clickup: "View task",
};

const dateLabel = (at: number) => new Date(at).toLocaleDateString(undefined, { weekday: "long", month: "long", day: "numeric" });
const shortTime = (at: number) => new Date(at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
const formatScheduleTime = (hhmm: string) => {
  const match = /^(\d{1,2}):(\d{2})$/.exec(hhmm.trim());
  if (!match) return hhmm;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  if (hour > 23 || minute > 59) return hhmm;
  return new Date(2000, 0, 1, hour, minute).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
};
const dayPart = (at: number) => {
  const hour = new Date(at).getHours();
  return hour < 12 ? "morning" : hour < 18 ? "afternoon" : "evening";
};

function Daybreak() {
  return (
    <svg class="daybreak" viewBox="0 0 310 176" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1">
      <g transform="translate(181 97)">
        <circle r="82" opacity=".25" />
        <circle r="73" stroke-dasharray="1 6" opacity=".6" />
        <circle r="48" opacity=".4" />
        <circle r="34" fill="currentColor" fill-opacity=".12" />
        <For each={Array.from({length: 48}, (_, i) => i)}>{(i) =>
          <path transform={"rotate(" + i * 7.5 + ")"} d={i % 4 === 0 ? "M0 -38V-66" : "M0 -38V-43"} />
        }</For>
        <path d="M0 -24Q2 -3 16 0Q2 3 0 24Q-2 3 -16 0Q-2 -3 0 -24Z" fill="currentColor" />
      </g>
      <path d="M12 135Q65 95 133 130T275 129L316 110V185H12" class="daybreak-hill" />
      <path d="M61 161Q117 118 169 138T314 120V186H61" class="daybreak-hill" />
      <path d="M11 171Q87 119 157 154T325 130M75 94h14m-7-7v14M275 45h16m-8-8v16M58 46h8m-4-4v8" opacity=".7" />
      <circle cx="146" cy="23" r="3" fill="currentColor" />
      <circle cx="244" cy="58" r="2" fill="currentColor" />
      <circle cx="277" cy="101" r="2" fill="currentColor" />
    </svg>
  );
}

export default function DailyBrief(props: {
  now: number;
  onSettings: (page: SettingsSection) => void;
  onInbox: () => void;
  onRoutines: () => void;
}) {
  const [journal, setJournal] = createSignal<Journal>();
  const [panel, setPanel] = createSignal<"options" | "history" | "read" | null>(null);
  const [selected, setSelected] = createSignal("");
  const [checked, setChecked] = createSignal<Source[]>([]);
  const [scheduled, setScheduled] = createSignal(false);
  const [time, setTime] = createSignal("08:00");
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [connected, setConnected] = createSignal<string[]>([]);
  const [confirm, setConfirm] = createSignal(false);
  const active = () => journal()?.active ?? null;
  const latest = () => journal()?.briefs[0];
  const current = () => journal()?.briefs.find((b) => b.id === selected());
  const today = () => latest() && new Date(latest()!.startedAt).toDateString() === new Date(props.now).toDateString();
  const events = () => remainingEvents(latest(), props.now);
  const first = () => !latest() && !journal()?.preferences.time;
  const settings = (id: Source): SettingsSection | null => {
    if (id === "gmail" || id === "slack") return "channels";
    return ["github", "linear", "clickup"].includes(id) ? "connectors" : null;
  };
  let version = 0;
  const reload = async () => {
    const mine = ++version;
    try {
      const data = await daily.load();
      if (version === mine) setJournal(data);
    } catch (e) {
      if (version === mine) setError(errorText(e));
    }
  };
  onMountAsync(async (keep) => {
    keep(await listen("daily_changed", () => void reload()));
    await reload();
  });

  const show = (view: ReturnType<typeof panel>) => {
    setConfirm(false);
    setError("");
    setPanel(view);
  };
  const open = (id: string) => {
    setSelected(id);
    show("read");
  };
  const configure = () => {
    const prefs = journal()?.preferences;
    if (!prefs) return;
    void Promise.all([mailbox.status().catch(() => null), api.listConnectors().catch(() => [])]).then(([channels, connectors]) => {
      setConnected([
        ...(channels?.gmail ? ["gmail"] : []),
        ...(channels?.slack ? ["slack"] : []),
        ...connectors.flatMap((c) => c.auth && c.catalogId ? [c.catalogId] : []),
      ]);
    });
    setChecked(prefs.sources);
    setScheduled(!!prefs.time);
    setTime(prefs.time ?? "08:00");
    show("options");
  };
  const run = async (action: () => Promise<void>) => {
    if (busy()) return;
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const prepare = async (retry?: string) => {
    const id = await daily.prepare(retry);
    await reload();
    if (journal()?.briefs.some((b) => b.id === id)) open(id);
  };
  const save = (start: boolean) => run(async () => {
    await daily.save({ sources: sourceIds.filter((id) => checked().includes(id)), time: scheduled() ? time() : null });
    await reload();
    if (start) await prepare();
    else show(null);
  });
  const remove = () => run(async () => {
    await daily.remove(selected());
    await reload();
    show(journal()?.briefs.length ? "history" : null);
  });
  const reportError = () => <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>;
  const detail = () => {
    if (active()) return "Checking your sources. You can leave this page.";
    if (today()) {
      const status = briefStatus(latest()!, active());
      return status.state === "Complete"
        ? "Your brief is ready. Prepared at " + shortTime(latest()!.startedAt) + "."
        : status.progress + " at " + shortTime(latest()!.startedAt) + ".";
    }
    const count = journal()?.preferences.sources.length;
    if (!count) return "Bring your calendar, messages and tasks into one brief.";
    if (first()) return "Choose what to check and get a read-only brief for today.";
    return "Ready to check " + count + (count === 1 ? " source." : " sources.");
  };

  return (
    <>
      <section class="daily-cover" aria-label="Daily brief">
        <Daybreak />
        <div class="daily-copy">
          <div class="daily-date">{dateLabel(props.now)}</div>
          <h2>Good {dayPart(props.now)}</h2>
          <p role="status">{detail()}</p>
          <div class="daily-actions">
            <button class="primary small" disabled={busy() || !journal()} onClick={() => {
              if (active()) open(active()!);
              else if (today()) open(latest()!.id);
              else if (first()) configure();
              else void run(() => prepare());
            }}>
              <ScrollIcon /> {active() ? "View progress" : today() ? "Open today’s brief" : "Prepare my day"}
            </button>
            <button class="ghost small" onClick={configure} disabled={busy() || !!active() || !journal()}><GearIcon /> Sources & schedule</button>
            <Show when={latest()}><button class="daily-link" onClick={() => show("history")}>History</button></Show>
          </div>
        </div>
      </section>
      <Show when={!panel()}>{reportError()}</Show>
      <Show when={!journal() && error()}><button class="ghost small" onClick={() => void run(reload)}>Try again</button></Show>
      <Show when={journal()?.preferences.time || (today() && !active() && latest()?.sections.some((s) => !completed(s)))}>
        <div class="daily-note">
          <Show when={journal()?.preferences.time}>{(t) => <span><ClockIcon /> Daily at {formatScheduleTime(t())} on this Mac</span>}</Show>
          <Show when={today() && !active() && latest()?.sections.some((s) => !completed(s))}>
            <button class="daily-link" onClick={() => open(latest()!.id)}>Some sources need attention <ChevronIcon /></button>
          </Show>
        </div>
      </Show>
      <Show when={events().length}>
        <div class="daily-events">
          <h2 class="section-title">Calendar from your brief</h2>
          <div class="list">
            <For each={events()}>{(event) => (
              <button class="list-row home-agent" onClick={() => open(latest()!.id)}>
                <ClockIcon />
                <span class="list-main">
                  <span class="list-title">{event.title}</span>
                  <span class="list-sub">{event.detail}</span>
                </span>
                <ChevronIcon />
              </button>
            )}</For>
          </div>
        </div>
      </Show>
      <Show when={panel()}>
        <Sheet label="Daily brief" wide={panel() !== "options"} onClose={() => show(null)}>
          <div class="daily-dialog">
            <div class="daily-head">
              <h1>{panel() === "options" ? "Sources & schedule" : panel() === "history" ? "Brief history" : "Daily brief"}</h1>
              <button class="icon-button" aria-label="Close daily brief" onClick={() => show(null)}><CloseIcon /></button>
            </div>
            {reportError()}
            <Show when={panel() === "options"}>
              <p class="daily-caption">Your brief stays on this Mac. It only reads the sources you select. It never sends messages or calls a model.</p>
              <div class="list daily-sources">
                <For each={sourceIds}>{(id) => (
                  <div class="list-row">
                    <label class="daily-source">
                      <input type="checkbox" checked={checked().includes(id)} onChange={(e) =>
                        setChecked(e.currentTarget.checked ? [...checked(), id] : checked().filter((s) => s !== id))} />
                      <span class="list-main"><span class="list-title">{sources[id][0]}</span><span class="list-sub">{sources[id][1]}</span></span>
                    </label>
                    <Show when={connected().includes(id)}><span class="list-sub">Connected</span></Show>
                    <Show when={!connected().includes(id) ? settings(id) : null}>{(page) =>
                      <button class="daily-link" aria-label={"Set up " + sources[id][0]} onClick={() => { show(null); props.onSettings(page()); }}>Set up</button>
                    }</Show>
                  </div>
                )}</For>
              </div>
              <div class="daily-head">
                <span class="list-main"><span class="list-title">Prepare automatically</span>
                  <span class="list-sub">Once a day in local time while Grimoire is open.</span></span>
                <Show when={scheduled()}><input type="time" aria-label="Daily brief time" value={time()} onInput={(e) => setTime(e.currentTarget.value)} /></Show>
                <Toggle label="Prepare automatically" checked={scheduled()} onChange={setScheduled} />
              </div>
              <div class="daily-actions daily-save">
                <button class="ghost small" disabled={busy() || !checked().length || (scheduled() && !time())} onClick={() => void save(false)}>Save</button>
                <button class="primary small" disabled={busy() || !checked().length || (scheduled() && !time())} onClick={() => void save(true)}>Save & prepare</button>
              </div>
            </Show>
            <Show when={panel() === "history"}>
              <p class="daily-caption">The 14 most recent briefs are kept on this Mac.</p>
              <div class="list">
                <For each={journal()?.briefs}>{(brief) => (
                  <button class="list-row home-agent" onClick={() => open(brief.id)}>
                    <span class="list-main"><span class="list-title">{dateLabel(brief.startedAt)}</span>
                      <span class="list-sub">{shortTime(brief.startedAt)} · {brief.scheduled ? "Scheduled" : "Manual"}</span>
                    </span>
                    <span class="list-sub">{briefStatus(brief, active()).state}</span><ChevronIcon />
                  </button>
                )}</For>
              </div>
            </Show>
            <Show when={panel() === "read" && current()}>{(brief) => {
              const status = () => briefStatus(brief(), active());
              return (
                <>
                  <div class="daily-head">
                    <div>
                      <h2>{dateLabel(brief().startedAt)}</h2>
                      <p class="daily-caption" role="status">{shortTime(brief().startedAt)} · {status().progress} · {status().state}</p>
                    </div>
                    <Show when={!active() && canRetry(brief(), journal()!.preferences, props.now)}>
                      <button class="ghost small" disabled={busy()} onClick={() => void run(() => prepare(brief().id))}><RefreshIcon /> Retry unfinished</button>
                    </Show>
                  </div>
                  <For each={brief().sections}>{(section) => (
                    <section class="list daily-section">
                      <div class="list-row">
                        <span class={["daily-indicator", { ok: completed(section), issue: !completed(section) && (!status().running || !!section.error) }]}>
                          {completed(section) ? <CheckIcon /> : <ClockIcon />}
                        </span>
                        <div class="list-main">
                          <h3 class="list-title">{sources[section.source][0]}</h3>
                          <p class="list-sub">{section.error ?? (completed(section)
                            ? (section.items.length ? sources[section.source][1] : "Nothing to show for this check.")
                            : status().running ? "Checking…" : "Interrupted before the check finished.")}</p>
                        </div>
                        <Show when={section.checkedAt}>{(t) => <time class="list-sub">{shortTime(t())}</time>}</Show>
                        <Show when={section.source === "grimoire"}>
                          <button class="daily-link" onClick={props.onInbox}>Inbox</button>
                          <button class="daily-link" onClick={props.onRoutines}>Rituals</button>
                        </Show>
                        <Show when={["mail", "calendar", "reminders"].includes(section.source)}>
                          <button class="daily-link" onClick={() => void run(() => daily.openApp(section.source))}>Open app</button>
                        </Show>
                        <Show when={section.error ? settings(section.source) : null}>{(page) =>
                          <button class="daily-link" aria-label={"Set up " + sources[section.source][0]} onClick={() => { show(null); props.onSettings(page()); }}>Set up</button>
                        }</Show>
                      </div>
                      <For each={section.items}>{(entry) =>
                        <div class="list-row">
                          <div class="list-main"><span>{entry.title}</span>
                            <Show when={entry.detail}><span class="list-sub">{entry.detail}</span></Show>
                          </div>
                          <Show when={entry.url}>{(url) =>
                            <button class="daily-link" onClick={() => void run(() => openUrl(url()))}>{actions[section.source] ?? "Open source"}</button>
                          }</Show>
                        </div>
                      }</For>
                    </section>
                  )}</For>
                  <div class="daily-actions">
                    <button class="daily-link" onClick={() => show("history")}>History</button>
                    <Show when={!active()}>
                      <button class="ghost small" onClick={() => setConfirm(!confirm())}>{confirm() ? "Cancel" : <><TrashIcon /> Delete</>}</button>
                      <Show when={confirm()} fallback={<button class="ghost small" disabled={busy()} onClick={() => void run(() => prepare())}>New brief</button>}>
                        <button class="ghost small" disabled={busy()} onClick={() => void remove()}>Delete this brief</button>
                      </Show>
                    </Show>
                  </div>
                </>
              );
            }}</Show>
          </div>
        </Sheet>
      </Show>
    </>
  );
}
