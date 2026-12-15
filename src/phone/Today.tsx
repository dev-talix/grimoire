import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { sources, type Brief } from "../daily";
import { useMac, errorText, type Familiar, type Today } from "./api";
import { FamiliarFace } from "./Face";
import { displayModel } from "./logic";
import { device, haptic, keepScreenAwake, native } from "./native";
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
  offline: boolean;
  revision: number;
  snapshot: Today | null;
  onSnapshot: (next: Today | null) => void;
  inbox: number | null;
  drafts: number | null;
  running: Familiar[];
  familiars: Familiar[];
  retrying?: boolean;
  retryError?: string;
  onRetry?: () => void;
  onTab: (tab: Tab) => void;
  onChat: (id: string) => void;
}) {
  const api = useMac();
  const snapshot = () => props.snapshot;
  const setSnapshot = (next: Today | null) => props.onSnapshot(next);
  const [error, setError] = createSignal("");
  const [speaking, setSpeaking] = createSignal(false);
  const [refreshing, setRefreshing] = createSignal(false);
  const [pullY, setPullY] = createSignal(0);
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
    if (props.supported === false) {
      silence();
      setSnapshot(null);
      setError("");
      return;
    }
    if (!props.supported) {
      silence();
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
      if (!snapshot()) setError(errorText(e));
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

  let pullStart: number | null = null;
  const onTouchStart = (e: TouchEvent) => {
    const main = (e.currentTarget as HTMLElement).closest(".phone-main");
    if (main && main.scrollTop <= 0 && !refreshing()) pullStart = e.touches[0].clientY;
    else pullStart = null;
  };
  const onTouchMove = (e: TouchEvent) => {
    if (pullStart === null) return;
    const dy = e.touches[0].clientY - pullStart;
    if (dy > 8) setPullY(Math.min(72, dy * 0.45));
    else setPullY(0);
  };
  const onTouchCancel = () => {
    pullStart = null;
    setPullY(0);
  };
  const onTouchEnd = () => {
    const pulled = pullY();
    pullStart = null;
    setPullY(0);
    if (pulled >= 52 && !refreshing()) {
      haptic("light");
      setRefreshing(true);
      void refresh().finally(() => setRefreshing(false));
    }
  };

  return (
    <section
      class="page today"
      aria-label="Today"
      onTouchStart={onTouchStart}
      onTouchMove={onTouchMove}
      onTouchEnd={onTouchEnd}
      onTouchCancel={onTouchCancel}
    >
      <Show when={pullY() > 16 || refreshing()}>
        <div class="pull-indicator" role="status">
          {refreshing() ? "Refreshing…" : pullY() >= 52 ? "Release to refresh" : "Pull to refresh"}
        </div>
      </Show>
      <div class="today-head">
        <h1 class="page-title">Today</h1>
        <span class="today-date">{new Date().toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" })}</span>
      </div>
      <div class="today-links">
        <button
          class="today-stat"
          disabled={props.inbox === null && props.offline}
          aria-label={
            props.inbox === null
              ? props.offline
                ? "Decisions waiting, unavailable while offline"
                : "Decisions waiting, loading"
              : undefined
          }
          onClick={() => props.onTab("inbox")}
        >
          <span class="today-stat-top">
            <strong aria-hidden={props.inbox === null ? "true" : undefined}>{props.inbox ?? "–"}</strong>
            <span class="chevron" aria-hidden="true">›</span>
          </span>
          <span class="today-stat-label">{props.inbox === 1 ? "Decision waiting" : "Decisions waiting"}</span>
        </button>
        <button
          class="today-stat"
          disabled={props.drafts === null && props.offline}
          aria-label={
            props.drafts === null
              ? props.offline
                ? "Drafts to review, unavailable while offline"
                : "Drafts to review, loading"
              : undefined
          }
          onClick={() => props.onTab("drafts")}
        >
          <span class="today-stat-top">
            <strong aria-hidden={props.drafts === null ? "true" : undefined}>{props.drafts ?? "–"}</strong>
            <span class="chevron" aria-hidden="true">›</span>
          </span>
          <span class="today-stat-label">{props.drafts === 1 ? "Draft to review" : "Drafts to review"}</span>
        </button>
      </div>
      <Show when={props.running.length}>
        <div class="today-group">
          <h2 class="section-heading">Working now</h2>
          <div class="familiars-card">
            <For each={props.running}>{(f) => (
              <button class="familiar-row" onClick={() => props.onChat(f.id)} style={{ "--agent": f.avatar.color }}>
                <FamiliarFace familiar={f} size={34} working />
                <span class="familiar-text">
                  <span class="familiar-name">{f.name}</span>
                  <span class="familiar-meta">Working…</span>
                </span>
                <span class="chevron" aria-hidden="true">›</span>
              </button>
            )}</For>
          </div>
        </div>
      </Show>
      <div class="brief-head">
        <div class="brief-head-copy">
          <h2 class="section-heading">Daily brief</h2>
          <Show when={snapshot()?.shared && snapshot()?.brief?.sections.length}>
            <p class="brief-stamp">Prepared at {new Date(snapshot()!.brief!.startedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })} on your Mac</p>
          </Show>
        </div>
        <Show when={native && snapshot()?.brief?.sections.length}>
          <button class="ghost read-brief" onClick={() => void listen(snapshot()!.brief!)}>
            {speaking() ? "Stop reading" : "Listen"}
          </button>
        </Show>
      </div>
      <Show when={error() && !props.offline}>
        <p role="alert" class="error-box">{error()}</p>
        <button class="ghost" onClick={() => void refresh()}>Try again</button>
      </Show>
      <Show when={props.supported === false}>
        <p class="card-detail">Open the Grimoire beta on your Mac to share a brief. You can still chat and review decisions here.</p>
      </Show>
      <Show when={props.supported !== false && !snapshot() && (props.offline || !error())}>
        <Show when={props.offline} fallback={<p class="hint" role="status">Checking your Mac…</p>}>
          <div class="card brief-offline" role="status">
            <p class="card-detail">Your brief loads when your Mac is back.</p>
            <Show when={props.retryError}>
              <p class="error-box" role="alert">{props.retryError}</p>
            </Show>
            <button
              type="button"
              class="ghost"
              disabled={props.retrying}
              onClick={() => (props.onRetry ? props.onRetry() : void refresh())}
            >
              {props.retrying ? "Retrying…" : "Try again"}
            </button>
          </div>
        </Show>
      </Show>
      <Show when={snapshot()}>{(result) => (
        <Show when={result().shared} fallback={
          <div class="card">
            <p class="card-detail">On your Mac, go to Settings, then Phone. Turn on Share brief for this phone.</p>
          </div>
        }>
          <Show when={result().brief?.sections.length ? result().brief : null} fallback={
            <div class="card">
              <p class="card-detail">No brief yet. Choose Prepare my day in Today on your Mac.</p>
            </div>
          }>{(brief) => (
            <div class="card brief-group">
              <For each={brief().sections}>{(section) => (
                <section class="brief-section" data-source={section.source}>
                  <div class="brief-card-head">
                    <span class="brief-dot" aria-hidden="true" />
                    <h3>{sources[section.source][0]}</h3>
                    <Show when={section.items.length > 1}>
                      <span class="brief-count">{section.items.length}</span>
                    </Show>
                  </div>
                  <div class="brief-items">
                    <For each={section.items} fallback={<p class="hint">{section.error || (section.checkedAt ? "Nothing pending" : "Waiting for a result")}</p>}>
                      {(item) => (
                        <div class="brief-item">
                          <p class="brief-item-title">{item.title}</p>
                          <Show when={item.detail}><p class="brief-item-detail">{item.detail}</p></Show>
                        </div>
                      )}
                    </For>
                  </div>
                </section>
              )}</For>
            </div>
          )}</Show>
        </Show>
      )}</Show>
      <Show when={props.familiars.length > 0}>
        <div class="today-group">
          <div class="section-head">
            <h2 class="section-heading">Familiars</h2>
            <button type="button" class="today-all-link" onClick={() => props.onTab("chat")}>
              All chats ›
            </button>
          </div>
          <div class="today-familiars">
            <For each={props.familiars}>
              {(f) => (
                <button class="today-familiar-chip" onClick={() => props.onChat(f.id)} style={{ "--agent": f.avatar.color }}>
                  <FamiliarFace familiar={f} size={28} working={props.running.some((r) => r.id === f.id)} />
                  <span class="today-familiar-copy">
                    <span class="today-familiar-name">{f.name}</span>
                    <span class="today-familiar-sub">
                      {props.running.some((r) => r.id === f.id) ? "Working…" : displayModel(f.model, f.provider)}
                    </span>
                  </span>
                </button>
              )}
            </For>
          </div>
        </div>
      </Show>
    </section>
  );
}
