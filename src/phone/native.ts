import { createEffect, createMemo } from "solid-js";

type Bridge = { postMessage: (message: string) => void };
type NativeTab = "inbox" | "drafts" | "chat";
type Action = "state" | "connection" | "request" | "scan" | "listen" | "finish" | "cancel" | "speak" | "silence" | "awake" | "push" | "forget";
export type Registration = { platform: "ios" | "android"; token: string };

declare global {
  interface Window {
    Grimoire?: Bridge;
    webkit?: { messageHandlers?: { grimoire?: Bridge } };
    grimoireReply?: (id: number, value: unknown, error: string | null) => void;
    grimoireOpen?: (tab: NativeTab) => void;
  }
}

// Only the bundled app may ask native code to use the paired Mac's credentials.
export const native = import.meta.env.MODE === "mobile";
const pending = new Map<number, (value: unknown, error: string | null) => void>();
let serial = 0;
let waiting: NativeTab | undefined;
let navigate: ((tab: NativeTab) => void) | undefined;

if (native) {
  window.grimoireReply = (id, value, error) => {
    pending.get(id)?.(value, error);
    pending.delete(id);
  };
  window.grimoireOpen = (tab) => {
    if (!["chat", "drafts", "inbox"].includes(tab)) return;
    if (navigate) navigate(tab);
    else waiting = tab;
  };
}

export function keepScreenAwake(active: () => boolean) {
  if (!native) return;
  createEffect(createMemo(active), (on) => {
    if (!on) return;
    void device("awake", { on: true }).catch(() => {});
    return () => { void device("awake", { on: false }).catch(() => {}); };
  });
}

export function onNotification(open: (tab: NativeTab) => void) {
  navigate = open;
  if (waiting) open(waiting);
  waiting = undefined;
  return () => { navigate = undefined; };
}

export function device<T = null>(action: Action, fields: Record<string, unknown> = {}): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const bridge = native && (window.webkit?.messageHandlers?.grimoire ?? window.Grimoire);
    if (!bridge) return reject(new Error("Open Grimoire on your phone to use this feature."));
    const id = ++serial;
    pending.set(id, (value, error) => error ? reject(new Error(error)) : resolve(value as T));
    try {
      bridge.postMessage(JSON.stringify({ id, action, ...fields }));
    } catch (error) {
      pending.delete(id);
      reject(error);
    }
  });
}
