import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { sources, type Brief } from "../daily";
import { api, errorText, type Familiar, type Today } from "./api";
import { FamiliarFace } from "./Face";
import { device, keepScreenAwake, native } from "./native";
import type { Tab } from "./Shell";

function reading(brief: Brief) {
  return brief.sections.map((section) => {
    const summary = section.error || (!section.checkedAt ? "Waiting for a result." :
      section.items.map((item) => [item.title, item.detail].filter(Boolean).join(". ")).join(". ") || "Nothing pending.");
    return sources[section.source][0] + ". " + summary;
  }).join(". ");
}

export default function TodayPage(props: {
  supported: boolean | undefined;
  revision: number;
  inbox: number;
  drafts: number;
  running: Familiar[];
  onTab: (tab: Tab) => void;
  onChat: (id: string) => void;
}) {
  const [snapshot, setSnapshot] = createSignal<Today | null>(null);
  const [error, setError] = createSignal("");
  const [speaking, setSpeaking] = createSignal(false);
  keepScreenAwake(speaking);
  let request = 0;
  let playback = 0;
  const silence = () => {
    playback++;
    if (speaking()) void device("silence").catch(() => {});
    setSpeaking(false);
  };
  const listen = async (brief: Brief) => {
    if (speaking()) return silence();
    const id = ++playback;
    setError("");
    setSpeaking(true);
    try {
      await device("speak", { text: reading(brief) });
    } catch (e) {
      if (id === playback) setError(errorText(e));
    } finally {
      if (id === playback) setSpeaking(false);
    }
  };
  const refresh = async () => {
    const id = ++request;
    if (!props.supported) {
      silence();
      setSnapshot(null);
      setError("");
      return;
    }
    setError("");
    try {
      const result = await api.today();
      if (id !== request) return;
      if (JSON.stringify(result) !== JSON.stringify(snapshot())) silence();
      setSnapshot(result);
    } catch (e) {
      if (id !== request) return;
      silence();
      setSnapshot(null);
      setError(errorText(e));
    }
  };
  createEffect(() => [props.revision, props.supported], () => void refresh());
  onSettled(() => {
    const resume = () => document.hidden ? silence() : void refresh();
    document.addEventListener("visibilitychange", resume);
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, 60_000);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", resume);
    };
  });
  onCleanup(() => { request++; silence(); });

  return (
    <section class="page today" aria-label="Today">
      <div class="today-head">
        <h1 class="page-title">Today</h1>
        <span class="hint">{new Date().toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" })}</span>
      </div>
      <div class="today-links">
        <button onClick={() => props.onTab("inbox")}><strong>{props.inbox}</strong> {props.inbox === 1 ? "decision" : "decisions"}</button>
        <button onClick={() => props.onTab("drafts")}><strong>{props.drafts}</strong> {props.drafts === 1 ? "draft" : "drafts"}</button>
      </div>
      <Show when={props.running.length}>
        <div>
          <h2 class="card-title">Working now</h2>
          <For each={props.running}>{(f) => (
            <button class="familiar-row" onClick={() => props.onChat(f.id)}>
              <FamiliarFace familiar={f} size={32} working />
              <span class="familiar-text">{f.name}</span>
              <span class="chevron" aria-hidden="true">›</span>
            </button>
          )}</For>
        </div>
      </Show>
      <div class="today-head">
        <h2 class="card-title">Daily brief</h2>
        <Show when={native && snapshot()?.brief?.sections.length}>
          <button class="ghost read-brief" onClick={() => void listen(snapshot()!.brief!)}>
            {speaking() ? "Stop reading" : "Listen"}
          </button>
        </Show>
      </div>
      <Show when={error()}>
        <p role="alert" class="error-box">{error()}</p>
        <button class="ghost" onClick={() => void refresh()}>Try again</button>
      </Show>
      <Show when={props.supported === false}>
        <p class="card-detail">Open the Grimoire beta on your Mac to share a brief. You can still chat and review decisions here.</p>
      </Show>
      <Show when={props.supported !== false && !snapshot() && !error()}><p class="hint" role="status">Checking your Mac…</p></Show>
      <Show when={snapshot()}>{(result) => (
        <Show when={result().shared} fallback={<p class="card-detail">On your Mac, go to Settings, then Phone. Turn on Share brief for this phone.</p>}>
          <Show when={result().brief?.sections.length ? result().brief : null} fallback={
            <p class="card-detail">No brief yet. Choose Prepare my day in Today on your Mac.</p>
          }>{(brief) => (
            <div class="brief">
              <p class="hint">Prepared at {new Date(brief().startedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })} on your Mac</p>
              <For each={brief().sections}>{(section) => (
                <section class="brief-section">
                  <h3>{sources[section.source][0]}</h3>
                  <For each={section.items} fallback={<p class="hint">{section.error || (section.checkedAt ? "Nothing pending" : "Waiting for a result")}</p>}>
                    {(item) => <div><p>{item.title}</p><p class="hint">{item.detail}</p></div>}
                  </For>
                </section>
              )}</For>
            </div>
          )}</Show>
        </Show>
      )}</Show>
    </section>
  );
}
