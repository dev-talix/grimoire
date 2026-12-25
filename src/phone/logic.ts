import type { Draft, InboxItem, InboxOption } from "../api";
import type { Message, ModelChoice } from "./api";
import { isApproval, optionsInOrder } from "../inboxList";
import { markdownToPlainText } from "../markdownCore";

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

/** Human-friendly conversation timestamp with date context when a message is from an earlier day. */
export function formatStamp(ms: number, now = Date.now()): string {
  const date = new Date(ms);
  const current = new Date(now);
  const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const sameDay =
    date.getFullYear() === current.getFullYear() &&
    date.getMonth() === current.getMonth() &&
    date.getDate() === current.getDate();
  if (sameDay) return time;
  const yesterday = new Date(current);
  yesterday.setDate(current.getDate() - 1);
  const isYesterday =
    date.getFullYear() === yesterday.getFullYear() &&
    date.getMonth() === yesterday.getMonth() &&
    date.getDate() === yesterday.getDate();
  if (isYesterday) return `Yesterday · ${time}`;
  const day = date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
  return `${day} · ${time}`;
}

const progress = { queued: "Queued", stopped: "Stopped", paused: "Paused", cancelled: "Cancelled", interrupted: "Interrupted" };

export function messageStatus(status: Message["status"]) {
  return status === "done" || status === "streaming" ? "" : progress[status];
}

/** Strips Markdown formatting via the lexer for clean previews, preserving literal punctuation and code. */
export function plainPreview(text: string): string {
  return markdownToPlainText(text);
}

export const PROVIDER_LABELS: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
  grok: "Grok Build",
  "opencode-agent": "OpenCode",
  muse: "Muse Code",
  copilot: "GitHub Copilot",
  ollama: "Ollama",
  lmstudio: "LM Studio",
};

/** Turns raw model IDs like "claude-haiku-5-5" or "gpt-6.2-sol" into readable display names. */
export function displayModel(model: string | null | undefined, provider: string): string {
  if (!model) return PROVIDER_LABELS[provider] ?? provider;
  const claude = /^claude-([a-z]+)-(\d+)-(\d+)/.exec(model);
  if (claude) return `${claude[1][0].toUpperCase()}${claude[1].slice(1)} ${claude[2]}.${claude[3]}`;
  if (/^gpt-/i.test(model)) {
    return model
      .split("-")
      .map((part, i) => (i === 0 ? "GPT" : part.charAt(0).toUpperCase() + part.slice(1)))
      .join(" ")
      .replace(/^GPT /, "GPT-");
  }
  return model;
}

/** The listed model a familiar runs: its saved pick, else the one it last ran, else the provider's default. */
export function currentModel(models: ModelChoice[], selected: string | null, active: string | null): string {
  if (selected) return selected;
  const ran = active ? models.find((m) => m.id === active) ?? models.find((m) => active.includes(m.id)) : undefined;
  return (ran ?? models.find((m) => m.isDefault))?.id ?? "";
}

export type AudioPhase = "idle" | "listening" | "finishing" | "speaking" | "waiting";

/** The microphones and voices this phone has. */
export type Sound = Record<"mics" | "voices", { id: string; name: string }[]>;

// A final transcript arrives before Solid commits the change from listening to idle.
export function canSubmit(phase: AudioPhase, handsFree: boolean, transcript: boolean, hasFile: boolean) {
  // Typing during a call takes the turn from the microphone, but waits while a reply is on its way.
  if (!transcript) return handsFree ? phase !== "waiting" && phase !== "finishing" : phase === "idle";
  return handsFree && !hasFile && (phase === "listening" || phase === "finishing" || phase === "idle");
}

// A long reply can keep streaming. Identical history refreshes must not extend the wait.
export function voiceProgress(messages: Message[], prompt: number | null) {
  if (prompt === null) return null;
  const later = messages.filter((m) => m.id > prompt);
  return `${prompt}:${later.length}:${later.reduce((length, m) => length + m.text.length, 0)}`;
}

export type VoiceReply = { text: string; over: boolean };

const sentences = new Intl.Segmenter(undefined, { granularity: "sentence" });

function spokenPart(row: Message): string {
  if (row.status === "done") return row.text.trim();
  const post = /\[post\]/i.exec(row.text);
  // Once [post] appears, nothing more will be added to the spoken prefix.
  if (post) return row.text.slice(0, post.index).trim();
  const parts = Array.from(sentences.segment(row.text));
  if (parts.length <= 1) return "";
  return row.text.slice(0, parts[parts.length - 1].index).trim();
}

// Never read another speaker's reply into an open microphone session.
export function voiceAnswer(messages: Message[], prompt: number, busy: boolean): VoiceReply | null | undefined {
  const request = messages.find((m) => m.id === prompt);
  // The familiar is busy with something else first.
  if (request?.status === "queued") return undefined;
  if (!request || request.status !== "done") return null;
  const later = messages.filter((m) => m.id > prompt);
  // The reply to something said on a call names it, so other messages and calls can come and go around it.
  const said = request.role === "heard";
  const ofCall = (m: Message) => m.role === "heard" || m.role === "spoken" || ((m.role === "assistant" || m.role === "error") && !!m.source);
  const replies = later.filter((m) => (said ? ofCall(m) && m.source === String(prompt) : !ofCall(m)));
  if (replies.some((m) => m.role === "user" || m.role === "error" || (m.status !== "done" && m.status !== "streaming"))) return null;
  const over = (!busy || later.some((m) => (m.role === "heard" || (said && m.role === "user")) && m.status === "done")) && !replies.some((m) => m.status === "streaming");
  if (!replies.length) return undefined;
  if (!said) {
    if (!over) return undefined;
    const text = replies.filter((m) => m.role === "assistant" && m.status === "done").slice(-1).map((m) => m.text).join("\n").trim();
    return text ? { text, over: true } : null;
  }
  // On a call nothing else shows what was said, so read all of it as sentences finish. What's posted is already in the chat.
  const text = replies.filter((m) => m.role === "spoken").map(spokenPart).filter(Boolean).join("\n");
  if (text) return { text, over };
  return over ? null : undefined;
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

/**
 * Recent pointer velocity in px/ms along the latest direction-consistent movement
 * (positive downward, negative upward), ignoring sub-3px finger-lift tremors and
 * decaying to 0 when the user pauses before release.
 */
export function recentDragVelocity(samples: readonly { y: number; t: number }[], now: number): number {
  if (samples.length < 2) return 0;
  const last = samples[samples.length - 1];
  if (now - last.t > 90) return 0;
  let dir = 0;
  for (let i = samples.length - 2; i >= 0 && last.t - samples[i].t <= 100; i--) {
    const net = last.y - samples[i].y;
    if (Math.abs(net) >= 3) {
      dir = Math.sign(net);
      break;
    }
  }
  if (dir === 0) return 0;
  let first = samples[samples.length - 2];
  let reverseAccum = 0;
  for (let i = samples.length - 2; i >= 0 && last.t - samples[i].t <= 100; i--) {
    const dy = samples[i + 1].y - samples[i].y;
    if (dy !== 0 && Math.sign(dy) !== dir) {
      reverseAccum += Math.abs(dy);
      if (reverseAccum >= 3) break;
    } else if (dy !== 0) {
      reverseAccum = 0;
      first = samples[i];
    } else {
      first = samples[i];
    }
  }
  const dt = Math.max(8, last.t - first.t);
  return (last.y - first.y) / dt;
}

/**
 * Duration and CSS cubic-bezier for dismissing a dragged sheet without a velocity jump.
 * Paused releases ease-in from rest; moving releases use the actual remaining distance and
 * match their initial slope (y1 / 0.2) to the finger's physical release speed, shortening
 * duration as needed so even very short fast finishes never clip against the Bézier slope cap.
 */
export function sheetDismissMotion(
  remaining: number,
  velocity: number,
): { flung: boolean; duration: number; easing: string } {
  const dist = Math.max(1, remaining);
  if (velocity <= 0.15) {
    return {
      flung: false,
      duration: Math.round(Math.max(180, Math.min(240, dist * 0.85))),
      easing: "cubic-bezier(0.32, 0, 0.67, 0)",
    };
  }
  const maxSlopeDur = (4.75 * dist) / velocity;
  const idealDur = (2.25 * dist) / velocity;
  const duration = Math.max(1, Math.floor(Math.min(280, maxSlopeDur, Math.max(140, idealDur))));
  const y1 = Math.max(0.02, Math.min(0.95, (velocity * duration * 0.2) / dist));
  return {
    flung: true,
    duration,
    easing: `cubic-bezier(0.2, ${y1.toFixed(3)}, 0.3, 1)`,
  };
}

export const MAX_MESSAGE_CHARS = 20_000;

export interface DraftSnapshot {
  text: string;
  file: File | null;
  resized: boolean;
}

export type RestoreFileMode = "keep" | "replace" | "text-only";

export interface RestoredSegment {
  seq: number;
  text: string;
}

export type MergeRestoredResult =
  | { ok: true; draft: DraftSnapshot; segments: RestoredSegment[] }
  | { ok: false; error: string };

const compareSeq = (a: { seq: number }, b: { seq: number }) =>
  a.seq === b.seq ? 0 : a.seq < b.seq ? -1 : 1;

/**
 * Insert a failed submission into the per-chat recovery queue ordered by pre-POST submission
 * sequence so out-of-order network failures (B failing before A) always recover chronologically.
 */
export function insertFailedDraft<T extends { seq: number }>(queue: readonly T[], item: T): T[] {
  return [...queue, item].sort(compareSeq);
}

/**
 * Reconciles the current composer text against previously tracked sequence-ordered segments,
 * anchoring both unchanged leading segments and unchanged trailing segments so editing either
 * a restored draft or the unsent suffix preserves every segment's chronological `seq`.
 */
export function reconcileDraftSegments(
  currentText: string,
  prevSegments: readonly RestoredSegment[],
): RestoredSegment[] {
  const trimmed = currentText.trim();
  if (!trimmed) return [];
  if (prevSegments.length === 0) return [{ seq: Number.POSITIVE_INFINITY, text: trimmed }];

  const joined = prevSegments.map((s) => s.text).join("\n");
  if (trimmed === joined) return [...prevSegments];

  let lead = 0;
  let start = 0;
  while (lead < prevSegments.length) {
    const seg = prevSegments[lead].text;
    if (trimmed.startsWith(seg, start)) {
      const end = start + seg.length;
      if (end === trimmed.length || trimmed[end] === "\n") {
        start = end === trimmed.length ? end : end + 1;
        lead++;
        continue;
      }
    }
    break;
  }

  let trail = 0;
  let end = trimmed.length;
  while (lead + trail < prevSegments.length) {
    const seg = prevSegments[prevSegments.length - 1 - trail].text;
    const candidateStart = end - seg.length;
    if (
      candidateStart >= start &&
      trimmed.slice(candidateStart, end) === seg &&
      (candidateStart === start || trimmed[candidateStart - 1] === "\n")
    ) {
      end = candidateStart === start ? candidateStart : candidateStart - 1;
      trail++;
      continue;
    }
    break;
  }

  const headSegs = prevSegments.slice(0, lead);
  const tailSegs = trail > 0 ? prevSegments.slice(prevSegments.length - trail) : [];
  const replaced = prevSegments.slice(lead, prevSegments.length - trail);
  const middle = trimmed.slice(start, end).replace(/^\n+|\n+$/g, "");

  if (!middle) return [...headSegs, ...tailSegs];
  if (replaced.length === 1) {
    return [...headSegs, { seq: replaced[0].seq, text: middle }, ...tailSegs];
  }
  if (replaced.length > 1) {
    const seq = replaced.some((s) => !Number.isFinite(s.seq))
      ? Number.POSITIVE_INFINITY
      : Math.min(...replaced.map((s) => s.seq));
    return [...headSegs, { seq, text: middle }, ...tailSegs];
  }
  if (tailSegs.length === 0) {
    return [...headSegs, { seq: Number.POSITIVE_INFINITY, text: middle }];
  }
  const insertSeq = headSegs.length > 0 ? headSegs[headSegs.length - 1].seq : tailSegs[0].seq;
  return [...headSegs, { seq: insertSeq, text: middle }, ...tailSegs];
}

/**
 * Merge a recovered failed submission into the current draft in exact chronological `seq` order
 * (handling auto-restored drafts, reverse-timing failures, and edits inside either restored or
 * unsent text) while enforcing the 20,000-character message limit.
 */
export function mergeRestoredDraft(
  current: DraftSnapshot,
  failed: DraftSnapshot & { seq?: number },
  opts?: { fileMode?: RestoreFileMode; replaceFile?: boolean; segments?: readonly RestoredSegment[]; maxChars?: number },
): MergeRestoredResult {
  const maxChars = opts?.maxChars ?? MAX_MESSAGE_CHARS;
  const baseSegments = reconcileDraftSegments(current.text, opts?.segments ?? []);
  const piece = failed.text.trim();
  const nextSegments = piece
    ? [...baseSegments, { seq: failed.seq ?? 0, text: piece }].sort(compareSeq)
    : baseSegments;
  const text = nextSegments.map((s) => s.text).join("\n");
  if (text.length > maxChars) {
    return {
      ok: false,
      error: `Combining these messages exceeds the ${maxChars.toLocaleString()}-character limit. Send or shorten your current draft first.`,
    };
  }
  const mode: RestoreFileMode = opts?.fileMode ?? (opts?.replaceFile ? "replace" : "keep");
  const useFailedFile = mode === "replace" ? !!failed.file : mode === "keep" && !current.file && !!failed.file;
  const keepCurrent = !useFailedFile && !!current.file;
  return {
    ok: true,
    segments: nextSegments,
    draft: {
      text,
      file: useFailedFile ? failed.file : keepCurrent ? current.file : null,
      resized: useFailedFile ? failed.resized : keepCurrent ? current.resized : false,
    },
  };
}
