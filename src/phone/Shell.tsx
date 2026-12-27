import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { RouteChoice } from "./Pair";
import type { Mode, Routes } from "./pairing";
import { useMac, errorText, type Profile, type PushStatus } from "./api";
import { recentDragVelocity, sheetDismissMotion } from "./logic";
import { device, haptic, native, type Registration } from "./native";

export type Tab = "today" | "inbox" | "drafts" | "chat";
export type Connection = "connecting" | "online" | "offline";

const FOCUSABLE =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

const CONNECTION_LABEL: Record<Connection, string> = {
  connecting: "Connecting",
  online: "Connected",
  offline: "Can't reach your Mac.",
};

function routeName(routes?: Routes) {
  return routes?.route === "lan" ? "Local network" : routes?.route === "tailscale" ? "Tailscale" : "";
}

export function TopBar(props: { mac: string; routes?: Routes; connection: Connection; refused?: boolean; onSettings: () => void; onHeight?: (h: number) => void }) {
  let headerEl!: HTMLElement;
  onSettled(() => {
    if (!headerEl || !props.onHeight) return;
    const measure = () => props.onHeight?.(Math.ceil(headerEl.getBoundingClientRect().height));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(headerEl);
    return () => ro.disconnect();
  });
  return (
    <header ref={headerEl} class="topbar">
      <div class="topbar-title">
        <span class="wordmark">Grimoire</span>
        <span class="topbar-mac">
          <span class={`dot ${props.connection}`} role="img" aria-label={CONNECTION_LABEL[props.connection]} />
          {props.connection === "offline" ? "Offline" : props.mac || "Your Mac"}
          <Show when={props.connection === "online" && routeName(props.routes)}>{(label) => <span> · {label()}</span>}</Show>
        </span>
      </div>
      <button class="icon-button" aria-label="Settings" onClick={props.onSettings}>
        <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <path d="M4 6h12M4 10h12M4 14h12" />
        </svg>
      </button>
      <Show when={props.connection === "offline"}>
        <p class="offline-line" role="status">
          <Show when={!props.refused} fallback={
            <>Your Mac says this phone isn't paired. Trying again. If this stays, open Settings, {native ? "forget this Mac" : "unpair this phone"}, then pair again.</>
          }>
            {CONNECTION_LABEL.offline} {props.routes?.mode === "lan" ? "Check Wi-Fi and local network access."
              : props.routes?.mode === "tailscale" || !native ? "Check Tailscale on both devices." : "Check Wi-Fi or turn on Tailscale."}
          </Show>
        </p>
      </Show>
    </header>
  );
}

const TABS: { id: Tab; label: string; icon: string }[] = [
  { id: "today", label: "Today", icon: "M3 5h14v12H3zM3 8h14M6 3v4m8-4v4M6 11h3m-3 3h6" },
  { id: "inbox", label: "Inbox", icon: "M3 12.5 5.2 4.6a1 1 0 0 1 1-.7h7.6a1 1 0 0 1 1 .7l2.2 7.9V16a.7.7 0 0 1-.7.7H3.7A.7.7 0 0 1 3 16zM3 12.5h4l1 2h4l1-2h4" },
  { id: "drafts", label: "Drafts", icon: "M4 4.5h12v9H8l-4 3zM7 8h6M7 10.5h4" },
  { id: "chat", label: "Chat", icon: "M10 3.5c3.9 0 7 2.6 7 5.8s-3.1 5.8-7 5.8c-.8 0-1.6-.1-2.3-.3L4 16.5l.9-3C3.7 12.4 3 10.9 3 9.3 3 6.1 6.1 3.5 10 3.5z" },
];

export function TabBar(props: { tab: Tab; inbox: number; drafts: number; onTab: (tab: Tab) => void; onHeight?: (h: number) => void }) {
  const count = (id: Tab) => (id === "inbox" ? props.inbox : id === "drafts" ? props.drafts : 0);
  let navEl!: HTMLElement;
  onSettled(() => {
    if (!navEl || !props.onHeight) return;
    const measure = () => props.onHeight?.(Math.ceil(navEl.getBoundingClientRect().height));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(navEl);
    return () => ro.disconnect();
  });
  return (
    <nav ref={navEl} class="tabbar" aria-label="Sections">
      <For each={TABS}>
        {(t) => (
          <button
            class={["tab", { active: props.tab === t.id }]}
            aria-current={props.tab === t.id ? "page" : undefined}
            aria-label={count(t.id) ? `${t.label}, ${count(t.id)} waiting` : t.label}
            onClick={() => props.onTab(t.id)}
          >
            <span class="tab-icon">
              <svg width="22" height="22" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
                <path d={t.icon} />
              </svg>
              <Show when={count(t.id)}>
                <span class="badge">{count(t.id)}</span>
              </Show>
            </span>
            <span>{t.label}</span>
          </button>
        )}
      </For>
    </nav>
  );
}

export function Toast(props: { text: string; onOpen: () => void }) {
  return (
    <button type="button" class="toast" onClick={props.onOpen}>
      {props.text}
    </button>
  );
}

export function Settings(props: {
  macs: Profile[];
  current: string;
  onSelect: (id: string) => void;
  onAdd: () => void;
  routes?: Routes;
  changeMode: (mode: Mode) => Promise<void>;
  supported: boolean | undefined;
  mac: string;
  /** The notification permission, or null when this browser can't show notifications here. */
  notify: NotificationPermission | null;
  onTurnOnAlerts: () => void;
  offline: boolean;
  onUnpair: (localOnly: boolean) => Promise<void>;
  onClose: () => void;
  registerDismiss?: (fn: () => void) => void;
}) {
  const api = useMac();
  const [error, setError] = createSignal("");
  const [status, setStatus] = createSignal<PushStatus | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [closing, setClosing] = createSignal(false);
  const [flung, setFlung] = createSignal(false);
  const [closeDuration, setCloseDuration] = createSignal(240);
  const [closeEase, setCloseEase] = createSignal("cubic-bezier(0.32, 0, 0.67, 0)");
  const [dragY, setDragY] = createSignal(0);
  const [dragging, setDragging] = createSignal(false);
  let sheetEl!: HTMLDivElement;
  let closeTimer: number | undefined;
  const opener = document.activeElement as HTMLElement | null;

  const dismiss = (opts?: { flung?: boolean; duration?: number; easing?: string }) => {
    if (closing()) return;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    setDragging(false);
    // Keep the dragged offset under reduced motion so the sheet fades out in place without snapping back.
    if (!reduced) setDragY(0);
    const dur = reduced ? 200 : (opts?.duration ?? 240);
    setFlung(!reduced && !!opts?.flung);
    setCloseDuration(dur);
    setCloseEase(reduced ? "linear" : (opts?.easing ?? "cubic-bezier(0.32, 0, 0.67, 0)"));
    setClosing(true);
    closeTimer = window.setTimeout(() => props.onClose(), dur);
  };
  props.registerDismiss?.(() => dismiss());

  createEffect(() => native && props.supported && !props.offline, (available) => {
    if (!available) { setStatus(null); return; }
    let current = true;
    void api.pushStatus().then((s) => { if (current) setStatus(s); }, (e) => { if (current) setError(errorText(e)); });
    return () => { current = false; };
  });
  const setAlerts = async (on: boolean) => {
    setSaving(true);
    setError("");
    try {
      setStatus(await api.push(on ? await device<Registration>("push") : null));
      haptic("success");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };
  const changeMode = async (mode: Mode) => {
    setSaving(true);
    setError("");
    try {
      await props.changeMode(mode);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };
  const [leaving, setLeaving] = createSignal(false);
  const [confirmUnpair, setConfirmUnpair] = createSignal(false);
  let confirmTimer: number | undefined;
  onCleanup(() => {
    clearTimeout(confirmTimer);
    clearTimeout(closeTimer);
  });

  // Keyboard trap, Escape dismissal, and focus restoration.
  onSettled(() => {
    if (sheetEl && !sheetEl.contains(document.activeElement)) {
      const first = sheetEl.querySelector<HTMLElement>(FOCUSABLE);
      (first ?? sheetEl).focus({ preventScroll: true });
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        dismiss();
        return;
      }
      if (e.key !== "Tab" || !sheetEl) return;
      const items = [...sheetEl.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null);
      if (!items.length) {
        e.preventDefault();
        sheetEl.focus();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      if (e.shiftKey && (document.activeElement === first || !sheetEl.contains(document.activeElement))) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    };
  });

  // Pointer drag-to-dismiss with upward rubber-banding and instantaneous release velocity tracking.
  let startY = 0;
  let lastY = 0;
  let dragSamples: { y: number; t: number }[] = [];
  const onDragStart = (e: PointerEvent) => {
    if (closing() || (e.target as HTMLElement).closest("button")) return;
    const now = performance.now();
    startY = e.clientY;
    lastY = e.clientY;
    dragSamples = [{ y: e.clientY, t: now }];
    setDragging(true);
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  };
  const onDragMove = (e: PointerEvent) => {
    if (!dragging()) return;
    const now = performance.now();
    lastY = e.clientY;
    dragSamples.push({ y: e.clientY, t: now });
    while (dragSamples.length > 2 && now - dragSamples[0].t > 120) dragSamples.shift();
    const raw = e.clientY - startY;
    setDragY(raw < 0 ? raw * 0.18 : raw);
  };
  const onDragCancel = () => {
    if (!dragging()) return;
    dragSamples = [];
    setDragging(false);
    setDragY(0);
  };
  const onDragEnd = () => {
    if (!dragging()) return;
    const delta = lastY - startY;
    const velocity = recentDragVelocity(dragSamples, performance.now());
    dragSamples = [];
    setDragging(false);
    if (velocity >= -0.25 && (delta > 88 || (delta > 28 && velocity > 0.45))) {
      haptic("light");
      const remaining = Math.max(1, (sheetEl?.getBoundingClientRect().height ?? 320) - Math.max(0, delta));
      dismiss(sheetDismissMotion(remaining, velocity));
    } else {
      setDragY(0);
    }
  };

  const unpair = async () => {
    if (!confirmUnpair()) {
      haptic("warning");
      setConfirmUnpair(true);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirmUnpair(false), 4000);
      return;
    }
    haptic("warning");
    setConfirmUnpair(false);
    setLeaving(true);
    setError("");
    try {
      await props.onUnpair(native && props.offline);
    } catch (e) {
      setError(errorText(e));
      setLeaving(false);
    }
  };

  const scrimStyle = () => {
    if (!dragging() || dragY() <= 0) return undefined;
    const progress = Math.min(1, dragY() / 320);
    return { opacity: String(Math.max(0.18, 1 - progress * 0.72)) };
  };
  const sheetStyle = () => {
    if (closing()) {
      if (dragY() !== 0 && window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
        return { transform: `translateY(${Math.round(dragY())}px)` };
      }
      return undefined;
    }
    if (dragging() || dragY() !== 0) {
      return { transform: `translateY(${Math.round(dragY())}px)` };
    }
    return undefined;
  };

  return (
    <div
      class="sheet-layer"
      style={{ "--sheet-close-dur": `${closeDuration()}ms`, "--sheet-close-ease": closeEase() }}
    >
      <div
        class={["sheet-scrim", { closing: closing(), flung: flung(), dragging: dragging() }]}
        style={scrimStyle()}
        onClick={() => dismiss()}
        aria-hidden="true"
      />
      <div
        ref={sheetEl}
        class={["sheet", { closing: closing(), flung: flung(), dragging: dragging() }]}
        style={sheetStyle()}
        role="dialog"
        aria-modal="true"
        aria-label="Settings"
        tabindex="-1"
      >
        <div
          class="sheet-drag-zone"
          onPointerDown={onDragStart}
          onPointerMove={onDragMove}
          onPointerUp={onDragEnd}
          onPointerCancel={onDragCancel}
        >
          <div class="sheet-grabber" aria-hidden="true" />
          <div class="sheet-head">
            <h2>Settings</h2>
            <button type="button" class="sheet-done" onClick={() => dismiss()}>
              Done
            </button>
          </div>
        </div>
        <Show when={native && props.current}>
          <section class="sheet-card">
            <Show when={props.macs.length > 1}>
              <label class="field">
                <span>Active Mac</span>
                <select value={props.current} disabled={saving() || leaving()} onChange={e => props.onSelect(e.currentTarget.value)}>
                  <For each={props.macs}>{m => <option value={m.id}>{m.name}</option>}</For>
                </select>
              </label>
              <p class="row-note">Today, Inbox and Drafts follow this Mac. Chat lists all your Macs.</p>
            </Show>
            <button type="button" disabled={saving() || leaving()} class="ghost wide" onClick={props.onAdd}>Pair another Mac</button>
          </section>
        </Show>
        <Show when={props.routes}>{(routes) => (
          <section class="sheet-row">
            <p class="row-title">{props.offline ? "Trying to reconnect" : routeName(routes()) || "Connecting"}</p>
            <Show when={routes().hasLan && routes().hasTailscale} fallback={
              <p class="row-note">{routes().hasLan
                ? "To add remote access, connect Tailscale on the Mac and pair again using a new QR code."
                : "To add local access, turn on Local network on your Mac and pair again using the QR code."}</p>
            }>
              <RouteChoice mode={routes().mode} disabled={saving() || leaving()} select={(mode) => void changeMode(mode)} />
              <p class="row-note">Automatic prefers your local network and switches to Tailscale when the Mac is out of reach.</p>
            </Show>
          </section>
        )}</Show>
        <Show when={props.supported === false}>
          <section class="sheet-card">
            <p class="row-title">Update Grimoire on your Mac</p>
            <p class="row-note">Use the matching Mac beta for attachments, Stop, daily briefs and alerts.</p>
          </section>
        </Show>
        <Show when={status()}>{(push) => (
          <section class="sheet-card">
            <div class="sheet-card-copy">
              <p class="row-title">Phone alerts</p>
              <p class="row-note">{push().available
                ? "Get alerts for replies, decisions and drafts. Alerts leave out names and message text."
                : "Set up the notification helper on your Mac for alerts when the app is closed."}</p>
            </div>
            <Show when={push().available || push().enabled}>
              <button class="ghost wide" disabled={saving() || leaving()} onClick={() => void setAlerts(!push().enabled)}>
                {push().enabled ? "Turn off alerts" : "Turn on alerts"}
              </button>
            </Show>
          </section>
        )}</Show>
        <Show when={props.notify}>
          {(permission) => (
            <section class="sheet-card">
              <div class="sheet-card-copy">
                <p class="row-title">Alerts</p>
                <p class="row-note">
                  {permission() === "granted"
                    ? "On. You'll get an alert when the page is in the background."
                    : permission() === "denied"
                      ? "Blocked in your browser's settings."
                      : "Get an alert when a familiar needs you and this page is in the background."}
                </p>
              </div>
              <Show when={permission() === "default"}>
                <button class="primary wide" onClick={props.onTurnOnAlerts}>
                  Turn on alerts
                </button>
              </Show>
            </section>
          )}
        </Show>
        <section class="sheet-card">
          <div class="sheet-card-copy">
            <p class="row-title">Paired with {props.mac || "your Mac"}</p>
            <p class="row-note">{native && props.offline ? "This only clears the phone. Remove it in Phone settings on your Mac to revoke access and alerts." :
              "Unpairing removes this Mac from your phone. You'll need a new code to reconnect."}</p>
          </div>
          <button class={["ghost danger wide", { confirming: confirmUnpair() }]} disabled={leaving() || saving()} onClick={() => void unpair()}>
            {confirmUnpair()
              ? native && props.offline ? "Tap again to forget this Mac" : "Tap again to unpair"
              : native && props.offline ? "Forget this Mac" : props.macs.length > 1 ? "Unpair this Mac" : "Unpair this phone"}
          </button>
        </section>
        <Show when={error()}>
          <p class="error-box" role="alert">
            {error()}
          </p>
        </Show>
      </div>
    </div>
  );
}
