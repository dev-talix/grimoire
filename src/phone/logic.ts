import type { Draft, InboxItem, InboxOption } from "../api";
import type { Message } from "./api";
import { isApproval, optionsInOrder } from "../inboxList";

export type PhoneEvent =
  | { kind: "message"; payload: Message }
  | { kind: "delta"; payload: { agentId: string; messageId: number; chunk: string } }
  | { kind: "status"; payload: { agentId: string; busy: boolean } }
  | { kind: "chat"; payload: { agentId: string } }
  | { kind: "inbox" | "drafts" | "familiars" | "today" | "linked"; payload?: unknown };

/**
 * One familiar's chat after an event. A message event adds or replaces a message by id; a delta
 * appends its chunk to the message it names. Events for other familiars leave the list alone.
 */
export function applyChatEvent(messages: Message[], agentId: string, event: PhoneEvent): Message[] {
  if (event.kind === "message") {
    const message = event.payload;
    if (message.agentId !== agentId) return messages;
    const at = messages.findIndex((m) => m.id === message.id);
    if (at === -1) return [...messages, message].sort((a, b) => a.id - b.id);
    return messages.map((m, i) => (i === at ? message : m));
  }
  if (event.kind === "delta") {
    const { messageId, chunk } = event.payload;
    if (event.payload.agentId !== agentId) return messages;
    return messages.map((m) => (m.id === messageId ? { ...m, text: m.text + chunk, status: "streaming" } : m));
  }
  return messages;
}

/**
 * A chat's history merged with what arrived while it loaded. A message the events added after the
 * history was read, or a longer copy of a reply still streaming, wins over the history's copy. A
 * finished reply in the history beats a partial one.
 */
export function mergeHistory(history: Message[], live: Message[]): Message[] {
  const byId = new Map(history.map((m) => [m.id, m]));
  for (const m of live) {
    const old = byId.get(m.id);
    const longer = old?.status === "streaming" && m.status === "streaming" && m.text.length > old.text.length;
    const newer = !old || longer || (m.updatedAt ?? m.createdAt) > (old.updatedAt ?? old.createdAt);
    if (newer) byId.set(m.id, m);
  }
  return [...byId.values()].sort((a, b) => a.id - b.id);
}

/** The answers a phone may give. Always allow is a lasting grant, so approvals leave it to the Mac. */
export function phoneOptions(item: InboxItem): InboxOption[] {
  const options = optionsInOrder(item);
  return isApproval(item) ? options.filter((o) => o.value !== "always") : options;
}

/** Approvals first, since they time out, then questions, oldest first. */
export function sortInbox(items: InboxItem[]): InboxItem[] {
  return [...items].sort((a, b) => Number(isApproval(b)) - Number(isApproval(a)) || (a.createdAt ?? 0) - (b.createdAt ?? 0));
}

export function titleText(waiting: number): string {
  return waiting > 0 ? `(${waiting}) Grimoire` : "Grimoire";
}

export const pendingDrafts = (drafts: Draft[]) => drafts.filter((d) => d.state === "draft");

type NameOf = (agentId: string) => string;

/** The banner for inbox items that weren't there before, or null. `before` is null on the first load. */
export function inboxAlert(before: Set<string> | null, items: InboxItem[], nameOf: NameOf): string | null {
  if (!before) return null;
  const fresh = sortInbox(items.filter((i) => !before.has(i.id)));
  if (fresh.length === 0) return null;
  const first = fresh[0];
  const head = isApproval(first) ? `${nameOf(first.agentId)} needs your OK` : `${nameOf(first.agentId)} asks: ${first.title}`;
  return fresh.length > 1 ? `${head} (and ${fresh.length - 1} more)` : head;
}

/** The banner for pending drafts that weren't there before, or null. */
export function draftAlert(before: Set<string> | null, drafts: Draft[], nameOf: NameOf): string | null {
  if (!before) return null;
  const fresh = pendingDrafts(drafts).filter((d) => !before.has(d.id));
  if (fresh.length === 0) return null;
  return fresh.length > 1 ? `${fresh.length} new drafts to send` : `${nameOf(fresh[0].agentId)} wrote a draft`;
}

/** The banner for a finished reply, unless the person is looking at that chat. */
export function replyAlert(event: PhoneEvent, watching: string | null, nameOf: NameOf): string | null {
  if (event.kind !== "status" || event.payload.busy) return null;
  if (event.payload.agentId === watching) return null;
  return `${nameOf(event.payload.agentId)} replied`;
}

/** How long to wait before retry number `attempt` (0-based): 2s, doubling, at most 30s. */
export function backoff(attempt: number): number {
  return Math.min(30_000, 2_000 * 2 ** Math.max(0, attempt));
}

/**
 * "5 minutes ago". The desktop's relativeTime lives in src/api.ts, which imports Tauri, so the phone
 * keeps its own short copy.
 */
export function timeAgo(ms: number, now = Date.now()): string {
  const diff = ms - now;
  const format = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
  for (const [unit, size] of [
    ["day", 86_400_000],
    ["hour", 3_600_000],
    ["minute", 60_000],
  ] as const) {
    if (Math.abs(diff) >= size * 0.98) return format.format(Math.round(diff / size), unit);
  }
  return "just now";
}

const progress = { queued: "Queued", stopped: "Stopped", paused: "Paused", cancelled: "Cancelled", interrupted: "Interrupted" };

export function messageStatus(status: Message["status"]) {
  return status === "done" || status === "streaming" ? "" : progress[status];
}

export type AudioPhase = "idle" | "listening" | "finishing" | "speaking" | "waiting";

// A final transcript arrives before Solid commits the change from listening to idle.
export function canSubmit(phase: AudioPhase, handsFree: boolean, transcript: boolean, hasFile: boolean) {
  if (!transcript) return !handsFree && phase === "idle";
  return handsFree && !hasFile && (phase === "listening" || phase === "finishing" || phase === "idle");
}

// A long reply can keep streaming. Identical history refreshes must not extend the wait.
export function voiceProgress(messages: Message[], prompt: number | null) {
  if (prompt === null) return null;
  const last = messages.at(-1);
  return last && last.id > prompt ? `${prompt}:${last.id}:${last.text.length}` : String(prompt);
}

// Never read another speaker's reply into an open microphone session.
export function voiceAnswer(messages: Message[], prompt: number, busy: boolean): string | null | undefined {
  const request = messages.find((m) => m.id === prompt);
  if (!request || request.status !== "done") return null;
  const replies = messages.filter((m) => m.id > prompt);
  if (replies.some((m) => m.role === "user" || m.role === "error" || (m.status !== "done" && m.status !== "streaming"))) return null;
  if (busy || !replies.length || replies.some((m) => m.status === "streaming")) return undefined;
  return replies.filter((m) => m.role === "assistant" && m.status === "done").at(-1)?.text.trim() || null;
}

export const uploadLimit = 4 * 1024 * 1024;

export function scaledPhoto(width: number, height: number) {
  const factor = Math.min(1, 2048 / Math.max(width, height));
  return { width: Math.max(1, Math.round(width * factor)), height: Math.max(1, Math.round(height * factor)) };
}

export async function smallerPhoto(file: File) {
  const error = new Error("Couldn’t resize this photo. Choose a smaller copy up to 4 MB.");
  const image = await createImageBitmap(file).catch(() => null);
  if (!image) throw error;
  const canvas = document.createElement("canvas");
  try {
    const { width, height } = scaledPhoto(image.width, image.height);
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) throw error;
    context.fillStyle = "white";
    context.fillRect(0, 0, width, height);
    context.drawImage(image, 0, 0, width, height);
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", 0.84));
    if (!blob || blob.size > uploadLimit) throw error;
    return new File([blob], file.name.replace(/\.[^.]+$/, "") + ".jpg", { type: blob.type });
  } finally {
    image.close();
    canvas.width = canvas.height = 0;
  }
}

export async function encodeFile(file: File) {
  if (file.size > uploadLimit) throw new Error("Choose a file up to 4 MB.");
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return { name: file.name, data: btoa(binary) };
}

// Offer a dialer only for a complete, unambiguous international number. Never accept dial codes.
export function callNumber(text: string): string | null {
  const line = text.split("\n").find((row) => /^(?:call|phone|tel)\s*:/i.test(row.trim()));
  if (!line) return null;
  const number = line.slice(line.indexOf(":") + 1).trim().replace(/[ ()-]/g, "");
  return /^\+[1-9]\d{6,14}$/.test(number) ? number : null;
}
