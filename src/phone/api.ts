import { createContext, useContext } from "solid-js";
import type { Draft, DraftEdits, InboxItem, Attachment, Message as DesktopMessage } from "../api";
import type { Avatar } from "../avatar";
import { device, native, type Registration } from "./native";
import type { Brief } from "../daily";
import type { Lan, Mode } from "./pairing";
import type { PhoneEvent } from "./logic";

export type { Draft, InboxItem };
export type Message = Omit<DesktopMessage, "attachments"> & {
  attachments?: Pick<Attachment, "name" | "kind" | "size">[];
};
export type Upload = { name: string; data: string };
export type Today = { shared: boolean; brief: Brief | null };
export type PushStatus = { available: boolean; enabled: boolean };

export interface Familiar {
  id: string;
  name: string;
  provider: string;
  acceptsFiles?: boolean;
  home?: { name: string; online: boolean };
  chatId?: string | null;
  recent?: Pick<Message, "role" | "text" | "status" | "createdAt">;
  model: string | null;
  avatar: Avatar;
}

export type ModelChoice = { id: string; name: string; description: string; isDefault: boolean };
/** `selected` is the familiar's saved model, or null for the provider's default. */
export type ModelList = { selected: string | null; active: string | null; models: ModelChoice[] };

export interface EventBatch {
  seq: number;
  epoch: string;
  events: PhoneEvent[];
  reset: boolean;
}

const TOKEN_KEY = "grimoire.phone.token";

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export const token = () => storage()?.getItem(TOKEN_KEY) ?? null;
export const saveToken = (value: string) => storage()?.setItem(TOKEN_KEY, value);
export const clearToken = () => storage()?.removeItem(TOKEN_KEY);

/** The code this phone last paired with, so opening its link again can say it was used. */
const USED_CODE_KEY = "grimoire.phone.usedCode";
export const usedCode = () => storage()?.getItem(USED_CODE_KEY) ?? "";

/** The microphone picked for calls, or "" to let the phone choose. */
export const savedMic = () => storage()?.getItem("grimoire.phone.mic") ?? "";
export const saveMic = (id: string) => storage()?.setItem("grimoire.phone.mic", id);
/** The voice picked for a familiar, or "" for the phone's default. */
export const savedVoice = (agentId: string) => storage()?.getItem(`grimoire.phone.voice.${agentId}`) ?? "";
export const saveVoice = (agentId: string, id: string) => storage()?.setItem(`grimoire.phone.voice.${agentId}`, id);

/** Raised once the Mac says it removed this phone, after the token is cleared, so the app can go back to pairing. */
export class Unauthorized extends Error {}

/** Raised for any other 401. The pairing stays, since the answer may come from another copy of Grimoire on that Mac. */
export class Refused extends Error {}

async function browserRequest(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal) {
  const headers: Record<string, string> = {};
  const saved = token();
  if (saved) headers.Authorization = `Bearer ${saved}`;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const res = await fetch(path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal });
  return { status: res.status, body: await res.json().catch(() => ({})) };
}

export type Profile = { id: string; name: string };
export type Target = { name: string; peerId?: string; online?: boolean };
export type Summon = { name: string; provider: "codex" | "claude"; peerId?: string };

export function companion(profileId?: string, onUnauthorized = () => {}) {
  let ended = false;
  const endSession = () => {
    ended = true;
    if (!native) clearToken();
  };

  async function call<T>(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal, pairing?: { origin?: string; lan?: Lan; mode?: Mode }): Promise<T> {
    if (ended) throw new Unauthorized("This session ended.");
    const res = native
      ? await device<{ status: number; body: unknown }>("request", { method, path, body, profileId, ...pairing })
      : await browserRequest(method, path, body, signal);
    if (ended || signal?.aborted) throw new Unauthorized("This session ended.");
    const removed = (res.body as { removed?: unknown } | null)?.removed === true;
    if (res.status === 401 && (removed || path === "/api/unpair")) {
      endSession();
      onUnauthorized();
      throw new Unauthorized("This phone is no longer paired.");
    }
    const data = res.body;
    if (res.status < 200 || res.status >= 300) {
      const reason = (data as { error?: unknown })?.error;
      // Not the Mac's own text, which says to pair again. The phone has to forget this Mac first.
      if (res.status === 401 && path !== "/api/pair") throw new Refused("Your Mac says this phone isn't paired.");
      throw new Error(typeof reason === "string" ? reason : `Request failed (${res.status}).`);
    }
    return data as T;
  }

  const id = encodeURIComponent;

  return {
    endSession,
    pair: async (code: string, name: string, origin?: string, lan?: Lan, mode?: Mode) => {
      const paired = await call<{ profileId?: string; token?: string; deviceId: string; mac: string }>("POST", "/api/pair", { code, name }, undefined, { origin, lan, mode });
      if (!native && paired.token) saveToken(paired.token);
      try {
        storage()?.setItem(USED_CODE_KEY, code);
      } catch { /* The phone is paired either way. */ }
      return paired.profileId;
    },
    today: () => call<Today>("GET", "/api/today"),
    pushStatus: () => call<PushStatus>("GET", "/api/push"),
    push: (registration: Registration | null) => call<PushStatus>("POST", "/api/push", { registration }),
    hello: () => call<{ mac: string; device: string; deviceId?: string; version: string; companionVersion?: number }>("GET", "/api/hello"),
    unpair: () => call<object>("POST", "/api/unpair"),
    inbox: () => call<InboxItem[]>("GET", "/api/inbox"),
    // Ids go in the body: approval ids come from the CLIs and may hold any character.
    answer: (item: InboxItem, answer: string) => call<object>("POST", "/api/inbox/answer", { id: item.id, kind: item.kind, answer }),
    dismiss: (item: InboxItem) => call<object>("POST", "/api/inbox/dismiss", { id: item.id }),
    drafts: () => call<Draft[]>("GET", "/api/drafts"),
    send: (draftId: string, edits: DraftEdits) => call<Draft>("POST", `/api/drafts/${id(draftId)}/send`, edits),
    discard: (draftId: string) => call<Draft>("POST", `/api/drafts/${id(draftId)}/discard`),
    familiars: () => call<{ familiars: Familiar[]; busy: string[]; installId?: string; summon?: Target[] }>("GET", "/api/familiars"),
    summon: (input: Summon) => call<Familiar>("POST", "/api/familiars", input),
    messages: (agentId: string) => call<Message[]>("GET", `/api/familiars/${id(agentId)}/messages?limit=50`),
    /** Warms the familiar on this Mac when a voice call connects. */
    startCall: (agentId: string) => call<object>("POST", `/api/familiars/${id(agentId)}/call`, {}),
    /** `said` marks something said on a call, which stays out of the chat. */
    post: (agentId: string, text: string, attachment?: Upload, said?: true) => call<Message>("POST", `/api/familiars/${id(agentId)}/messages`, { text, attachment, call: said }),
    /** Whether the person hears the reply to something said on a call. If not, the Mac puts both in the chat. */
    heard: (agentId: string, messageId: number, heard: boolean) => call<object>("POST", `/api/familiars/${id(agentId)}/heard`, { messageId, heard }),
    stop: (agentId: string) => call<object>("POST", `/api/familiars/${id(agentId)}/stop`, {}),
    models: (agentId: string) => call<ModelList>("GET", `/api/familiars/${id(agentId)}/models`),
    setModel: (agentId: string, model: string) => call<Familiar>("POST", `/api/familiars/${id(agentId)}/model`, { model }),
    events: (after: number | null, signal?: AbortSignal) =>
      call<EventBatch>("GET", after === null ? "/api/events" : `/api/events?after=${after}&wait=25`, undefined, signal),
  };
}

export const MacApi = createContext<ReturnType<typeof companion>>();
export function useMac() {
  const api = useContext(MacApi);
  if (!api) throw new Error("Missing paired Mac.");
  return api;
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : typeof error === "string" ? error : "Something went wrong.";
}
