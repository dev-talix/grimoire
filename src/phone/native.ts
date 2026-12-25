import { createEffect, createMemo } from "solid-js";

type Bridge = { postMessage: (message: string) => void };
type NativeTab = "inbox" | "drafts" | "chat";
export type AlertDestination = { tab: NativeTab; deviceId?: string };
type Action = "state" | "connection" | "request" | "scan" | "listen" | "finish" | "cancel" | "speak" | "silence" | "sound" | "awake" | "push" | "forget" | "haptic" | "nav";
export type HapticStyle = "light" | "medium" | "success" | "warning" | "error";
export type SwipePhase = "move" | "commit" | "cancel";
export type Registration = { platform: "ios" | "android"; token: string };

declare global {
  interface Window {
    Grimoire?: Bridge;
    webkit?: { messageHandlers?: { grimoire?: Bridge } };
    grimoireReply?: (id: number, value: unknown, error: string | null) => void;
    grimoireStarted?: (id: number) => void;
    grimoireOpen?: (tab: NativeTab, deviceId?: string) => void;
    grimoirePairing?: (link: string) => void;
    grimoireBack?: () => boolean;
    grimoireSwipe?: (progress: number, phase: SwipePhase) => void;
  }
}

// Only the bundled app may ask native code to use the paired Mac's credentials.
export const native = import.meta.env.MODE === "mobile";
const pending = new Map<number, (value: unknown, error: string | null) => void>();
const starting = new Map<number, () => void>();
let serial = 0;
let waiting: AlertDestination | undefined;
let navigate: ((target: AlertDestination) => void) | undefined;
let waitingPairingLink: string | undefined;
let pairingLinkHandler: ((link: string) => void) | undefined;
let backHandler: (() => boolean) | undefined;
let swipeHandler: ((progress: number, phase: SwipePhase) => void) | undefined;

if (native) {
  window.grimoireReply = (id, value, error) => {
    pending.get(id)?.(value, error);
    pending.delete(id);
    starting.delete(id);
  };
  window.grimoireStarted = (id) => {
    starting.get(id)?.();
    starting.delete(id);
  };
  window.grimoireOpen = (tab, deviceId) => {
    if (!["chat", "drafts", "inbox"].includes(tab)) return;
    const target = { tab, deviceId };
    if (navigate) navigate(target);
    else waiting = target;
  };
  window.grimoirePairing = (link) => {
    if (typeof link !== "string") return;
    if (pairingLinkHandler) pairingLinkHandler(link);
    else waitingPairingLink = link;
  };
}

window.grimoireBack = () => backHandler?.() ?? false;
window.grimoireSwipe = (progress, phase) => swipeHandler?.(progress, phase);

export function keepScreenAwake(active: () => boolean) {
  if (!native) return;
  createEffect(createMemo(active), (on) => {
    if (!on) return;
    void device("awake", { on: true }).catch(() => {});
    return () => { void device("awake", { on: false }).catch(() => {}); };
  });
}

export function onNotification(open: (target: AlertDestination) => void) {
  navigate = open;
  if (waiting) open(waiting);
  waiting = undefined;
  return () => { if (navigate === open) navigate = undefined; };
}

/** Calls `open` with a pairing link the phone was opened with, now or once the app is listening. */
export function onPairingLink(open: (link: string) => void) {
  pairingLinkHandler = open;
  if (waitingPairingLink) open(waitingPairingLink);
  waitingPairingLink = undefined;
  return () => { if (pairingLinkHandler === open) pairingLinkHandler = undefined; };
}

/** Registers a native Back handler (Android hardware Back & iOS left-edge swipe). Return true if consumed. */
export function onBack(handle: () => boolean) {
  backHandler = handle;
  return () => {
    if (backHandler === handle) backHandler = undefined;
  };
}

/** Registers an interactive iOS edge-swipe handler driving real 1:1 conversation translation. */
export function onSwipe(handle: (progress: number, phase: SwipePhase) => void) {
  swipeHandler = handle;
  return () => {
    if (swipeHandler === handle) swipeHandler = undefined;
  };
}

/** Tells iOS and Android whether in-app Back can consume a gesture (enabling native predictive back on root screens). */
export function setCanGoBack(canGoBack: boolean) {
  if (!native) return;
  void device("nav", { canGoBack }).catch(() => {});
}

/** Triggers subtle native tactile feedback when running inside the iOS/Android shell. */
export function haptic(style: HapticStyle) {
  if (!native) return;
  void device("haptic", { style }).catch(() => {});
}

/** Asks native code to do something. `onStart` runs once speech can be heard, for "speak". */
export function device<T = null>(action: Action, fields: Record<string, unknown> = {}, onStart?: () => void): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const bridge = native && (window.webkit?.messageHandlers?.grimoire ?? window.Grimoire);
    if (!bridge) return reject(new Error("Open Grimoire on your phone to use this feature."));
    const id = ++serial;
    pending.set(id, (value, error) => error ? reject(new Error(error)) : resolve(value as T));
    if (onStart) starting.set(id, onStart);
    try {
      bridge.postMessage(JSON.stringify({ id, action, ...fields }));
    } catch (error) {
      pending.delete(id);
      starting.delete(id);
      reject(error);
    }
  });
}
