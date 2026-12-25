import { directory, type Mac } from "./directory";
import { createEffect, createMemo, createSignal, flush, For, onCleanup, onSettled, Show } from "solid-js";
import { renderMarkdown } from "../markdownCore";
import { useMac, errorText, savedMic, savedVoice, saveMic, saveVoice, type Familiar, type Message } from "./api";
import { CallBar, CallIcon } from "../CallBar";
import { device, haptic, keepScreenAwake, native } from "./native";
import { type AudioPhase, MAX_MESSAGE_CHARS, type RestoreFileMode, type Sound, callNumber, canSubmit, displayModel, encodeFile, formatStamp, messageStatus, plainPreview, smallerPhoto, timeAgo, uploadLimit, voiceAnswer, voiceProgress } from "./logic";
import { FamiliarFace } from "./Face";
import { ModelPicker } from "./ModelPicker";

export type ChatDraft = { text: string; file: File | null; resized: boolean };
export type QueuedFailedDraft = ChatDraft & { seq: number };
export type FailedSend = { drafts: QueuedFailedDraft[]; error: string };

export function ChatList(props: {
  macs: Mac[];
  current: string;
  offline?: boolean;
  retrying?: boolean;
  retryError?: string;
  onRetry?: () => void;
}) {
  const list = createMemo(() => directory(props.macs));
  const [creating, setCreating] = createSignal(false);
  const [name, setName] = createSignal("");
  const [provider, setProvider] = createSignal<"codex" | "claude">("codex");
  const [destination, setDestination] = createSignal("");
  const target = () => list().targets.find(t => t.key === destination());
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  let disposed = false;
  onCleanup(() => { disposed = true; });
  let input!: HTMLInputElement;
  let toggle!: HTMLButtonElement;
  const showForm = (open: boolean) => {
    setError("");
    if (open) {
      const online = list().targets.filter(t => t.online);
      setDestination((online.find(t => t.mac.id === props.current && !t.peerId) ?? online[0])?.key ?? "");
    }
    setCreating(open);
    requestAnimationFrame(() => (open ? input : toggle)?.focus());
  };
  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    const host = target();
    if (!host?.online || !name().trim() || saving()) return;
    setSaving(true);
    setError("");
    try {
      const id = await host.mac.summon({ name: name().trim(), provider: provider(), peerId: host.peerId });
      if (disposed) return;
      host.mac.open(id);
      setCreating(false);
      setName("");
      haptic("success");
    } catch (e) {
      setError(errorText(e) + " Check Chat before trying again.");
    } finally {
      setSaving(false);
    }
  };
  return (
    <section class="page" aria-label="Chat">
      <div class="chat-heading">
        <h1 class="page-title">Chat</h1>
        <Show when={list().targets.length > 0 || creating()}>
          <button ref={toggle} class="ghost" aria-expanded={creating() ? "true" : "false"} disabled={saving() || (!creating() && !list().targets.some(t => t.online))}
            onClick={() => showForm(!creating())}>{creating() ? "Cancel" : "+ Summon"}</button>
        </Show>
      </div>
      <Show when={creating()}>
        <form class="sheet-card" onSubmit={submit} aria-label="Summon a familiar" onKeyDown={e => {
          if (e.key === "Escape" && !saving()) showForm(false);
        }}>
          <label class="field">
            <span>Familiar name</span>
            <input ref={input} maxlength={60} required value={name()} placeholder="Researcher" disabled={saving()}
              onInput={e => setName(e.currentTarget.value)} />
          </label>
          <label class="field">
            <span>Runs on</span>
            <select value={destination()} disabled={saving()} onChange={e => setDestination(e.currentTarget.value)}>
              <Show when={!target()}><option value={destination()} disabled>Choose a Mac</option></Show>
              <For each={list().targets} keyed={t => t.key}>{t => (
                <option value={t().key} disabled={!t().online}>
                  {t().name}{t().peerId ? " via " + t().mac.name : ""}{t().online ? "" : " (offline)"}
                </option>
              )}</For>
            </select>
          </label>
          <label class="field">
            <span>Provider</span>
            <select value={provider()} disabled={saving()} onChange={e => setProvider(e.currentTarget.value === "claude" ? "claude" : "codex")}>
              <option value="codex">Codex</option>
              <option value="claude">Claude</option>
            </select>
          </label>
          <p class="row-note">{target()?.online ? "Uses the provider’s default model and a new workspace on that Mac." : "Choose a connected Mac with Summon enabled."}</p>
          <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
          <button type="submit" class="primary wide" disabled={saving() || !target()?.online || !name().trim()}>
            {saving() ? "Summoning…" : "Summon familiar"}
          </button>
        </form>
      </Show>
      <Show when={!creating() && !list().targets.length && props.macs.some(m => m.targets && m.online)}>
        <p class="hint">To summon a familiar, turn on Summon for this phone in Settings › Phone on your Mac.</p>
      </Show>
      <Show when={list().rows.length === 0 && !creating()}>
        <Show
          when={props.macs.some(m => m.loaded)}
          fallback={
            <Show
              when={props.offline}
              fallback={<p class="hint" role="status">Checking your Mac…</p>}
            >
              <div class="card brief-offline" role="status">
                <p class="card-detail">Familiars load when your Mac is back.</p>
                <Show when={props.retryError}>
                  <p class="error-box" role="alert">{props.retryError}</p>
                </Show>
                <button type="button" class="ghost" disabled={props.retrying} onClick={() => props.onRetry?.()}>
                  {props.retrying ? "Retrying…" : "Try again"}
                </button>
              </div>
            </Show>
          }
        >
          <div class="empty">
            <p class="empty-title">No familiars yet</p>
            <p>{list().targets.length ? "Tap Summon to create your first familiar." : "Create one on your Mac or turn on Linked chat in Phone settings."}</p>
          </div>
        </Show>
      </Show>
      <Show when={list().rows.length > 0}>
        <ul class="familiars familiars-card">
          <For each={list().rows} keyed={(f) => f.key}>
            {(f) => (
              <li>
                <button
                  class="familiar-row"
                  data-familiar-id={f().id}
                  disabled={f().offline}
                  aria-label={`Chat with ${f().name} on ${f().home?.name ?? f().mac.name}`}
                  onClick={() => f().mac.open(f().id)}
                  style={{ "--agent": f().avatar.color }}
                >
                  <span class="familiar-avatar-wrap">
                    <FamiliarFace familiar={f()} size={42} working={f().mac.busy.includes(f().id)} />
                  </span>
                  <span class="familiar-text">
                    <span class="row-summary">
                      <span class="familiar-name">{f().name}</span>
                      <Show when={f().mac.pending(f().id) > 0}>
                        <span class="familiar-pending">{f().mac.pending(f().id)} waiting</span>
                      </Show>
                      <Show when={f().recent}>
                        {(last) => <span class="familiar-time">{timeAgo(last().createdAt)}</span>}
                      </Show>
                    </span>
                    <span class="familiar-meta">
                      {(f().home || props.macs.length > 1) && (f().home?.name ?? f().mac.name) + " · "}
                      {f().offline
                        ? "Offline"
                        : f().mac.busy.includes(f().id)
                          ? "Working…"
                          : f().recent
                            ? (messageStatus(f().recent!.status) ? messageStatus(f().recent!.status) + " · " : f().recent!.role === "user" ? "You · " : "") +
                              (plainPreview(f().recent!.text) || (f().recent!.text.trim() ? "Code snippet" : "Attachment"))
                            : displayModel(f().model, f().provider)}
                    </span>
                  </span>
                  <span class="chevron" aria-hidden="true">
                    ›
                  </span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

/** How long a call stays open without a word. */
const SILENCE_MS = 120_000;

const VISIBLE_ROLES = new Set<Message["role"]>(["user", "assistant", "error"]);

function sameDay(a: number, b: number) {
  const x = new Date(a);
  const y = new Date(b);
  return x.getFullYear() === y.getFullYear() && x.getMonth() === y.getMonth() && x.getDate() === y.getDate();
}

export function Conversation(props: {
  familiar: Familiar;
  canStop: boolean;
  /** Whether the Mac keeps what's said on a call out of the chat. */
  quietCalls: boolean;
  /** Whether the Mac lets this phone change the familiar's model. */
  canPickModel: boolean;
  onFamiliarChanged: (f: Familiar) => void;
  active: boolean;
  offline: boolean;
  pendingCount: number;
  onOpenInbox: () => void;
  historyError: string;
  historyLoaded: boolean;
  animateEnter?: boolean;
  liveIds?: Set<number>;
  seenIds?: Set<number>;
  retry: () => void;
  messages: Message[];
  busy: boolean;
  draft: ChatDraft;
  failedSend?: FailedSend;
  onClearFailedSend?: () => void;
  onRestoreFailedSend?: (fileMode?: RestoreFileMode) => void;
  claimSendSeq?: () => number;
  onSendFailed?: (submitted: QueuedFailedDraft, error: string) => void;
  onDraftChange: (patch: Partial<ChatDraft>) => void;
  initialScroll?: number;
  onScrollChange?: (top: number) => void;
  swipeProgress?: number;
  swipePhase?: "idle" | "dragging" | "committing" | "cancelling";
  onBack: () => void;
  onSent: (m: Message) => void;
}) {
  const api = useMac();
  const [sending, setSending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [resizing, setResizing] = createSignal(false);
  const [stopPrompt, setStopPrompt] = createSignal(false);
  const [audio, setAudio] = createSignal<AudioPhase>("idle");
  const [handsFree, setHandsFree] = createSignal(false);
  const [muted, setMuted] = createSignal(false);
  const [sound, setSound] = createSignal<Sound | null>(null);
  const [mic, setMic] = createSignal(savedMic());
  const [voice, setVoice] = createSignal(savedVoice(props.familiar.id));
  const [awaiting, setAwaiting] = createSignal<number | null>(null);
  const [entering, setEntering] = createSignal(
    (props.animateEnter ?? true) && !window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  const [pendingSubmission, setPendingSubmission] = createSignal<ChatDraft | null>(null);
  const text = () => pendingSubmission()?.text ?? props.draft.text;
  const file = () => pendingSubmission()?.file ?? props.draft.file;
  const resized = () => pendingSubmission()?.resized ?? props.draft.resized;
  const setText = (next: string | ((current: string) => string)) =>
    props.onDraftChange({ text: typeof next === "function" ? next(props.draft.text) : next });
  const setFile = (next: File | null) => props.onDraftChange({ file: next });
  const setResized = (next: boolean) => props.onDraftChange({ resized: next });

  const recording = () => audio() === "listening" || audio() === "finishing";
  const dictating = () => recording() && !handsFree();
  // What was last said on a call, until the end of its reply can be heard.
  let unheard: { agent: string; id: number } | null = null;
  let acknowledged = false;
  let spoken = 0;
  let started = false;
  let reading = false;
  let version = 0;
  let disposed = false;
  let picker!: HTMLInputElement;
  let textareaEl!: HTMLTextAreaElement;
  let list!: HTMLDivElement;
  let stick = props.initialScroll === undefined;
  let initialRestored = false;
  let seededHistory = false;
  const knownIds = new Set<number>();
  const freshIds = new Set<number>();

  const supportsFieldSizing = typeof CSS !== "undefined" && typeof CSS.supports === "function" && CSS.supports("field-sizing", "content");

  const syncComposerHeight = () => {
    if (!textareaEl) return;
    if (supportsFieldSizing) {
      textareaEl.style.height = "";
      return;
    }
    textareaEl.style.height = "";
    if (!text()) return;
    const borders = textareaEl.offsetHeight - textareaEl.clientHeight;
    textareaEl.style.height = "0px";
    textareaEl.style.minHeight = "0px";
    const needed = Math.max(44, Math.min(textareaEl.scrollHeight + borders, 160));
    textareaEl.style.minHeight = "";
    textareaEl.style.height = `${needed}px`;
  };

  const shown = createMemo(() =>
    props.messages.filter((m) => VISIBLE_ROLES.has(m.role) && (m.text || m.attachments?.length || m.status !== "done")),
  );
  // Seed initial history once the history fetch completes (even if empty), so only genuinely live messages animate.
  createEffect(
    () => [props.historyLoaded, shown().length] as const,
    ([loaded]) => {
      if (!seededHistory && loaded) {
        seededHistory = true;
        for (const item of shown()) {
          if (!freshIds.has(item.id) && !props.liveIds?.has(item.id)) knownIds.add(item.id);
        }
        if (!initialRestored && list && props.initialScroll !== undefined) {
          initialRestored = true;
          requestAnimationFrame(() => {
            if (list) list.scrollTop = props.initialScroll!;
          });
        }
      }
    },
  );
  const goBack = () => {
    if (props.swipePhase === "committing") return;
    haptic("light");
    props.onBack();
  };
  // Key rows by primitive message ID so streaming deltas update text in place without remounting or replaying bubble animations.
  const shownIds = createMemo(() => shown().map((m) => m.id));
  const byId = createMemo(() => new Map(shown().map((m, idx) => [m.id, { m, idx }])));

  onSettled(() => {
    const enterTimer = window.setTimeout(() => setEntering(false), 210);
    requestAnimationFrame(syncComposerHeight);
    let ro: ResizeObserver | undefined;
    if (textareaEl && !supportsFieldSizing) {
      ro = new ResizeObserver(() => syncComposerHeight());
      ro.observe(textareaEl);
    }
    const onResize = () => syncComposerHeight();
    window.addEventListener("resize", onResize);
    document.addEventListener("visibilitychange", onResize);
    if (list && props.initialScroll !== undefined) {
      requestAnimationFrame(() => {
        if (list) list.scrollTop = props.initialScroll!;
      });
    }
    return () => {
      clearTimeout(enterTimer);
      ro?.disconnect();
      window.removeEventListener("resize", onResize);
      document.removeEventListener("visibilitychange", onResize);
    };
  });

  createEffect(text, () => {
    requestAnimationFrame(syncComposerHeight);
  });

  // Stay at the bottom as replies stream in, unless the person scrolled up to read.
  createEffect(
    () => {
      const last = shown().at(-1);
      return `${shown().length}:${last?.text.length ?? 0}`;
    },
    () => {
      if (stick) requestAnimationFrame(() => list && (list.scrollTop = list.scrollHeight));
    },
  );

  const tellMac = (said: typeof unheard, heard: boolean) => {
    if (!said) return;
    void api.heard(said.agent, said.id, heard).catch(() => {});
  };

  // Once a reply is finished, the Mac waits only seconds to learn it's being heard, so say so while an
  // earlier part plays. If the rest never starts, `dropReply` takes it back and the reply goes in the chat.
  const hear = (answer = reply()) => {
    if (!answer?.over || !started) return;
    if (!acknowledged) tellMac(unheard, true);
    acknowledged = true;
    if (!answer.text.slice(spoken).trim()) unheard = null;
  };

  const dropReply = () => {
    tellMac(unheard, false);
    unheard = null;
    acknowledged = false;
    spoken = 0;
    started = false;
    reading = false;
    setAwaiting(null);
  };

  const quiet = () => {
    version++;
    dropReply();
    if (recording()) void device("cancel").catch(() => {});
    if (audio() === "speaking") void device("silence").catch(() => {});
    setAudio("idle");
    setHandsFree(false);
    setMuted(false);
  };

  keepScreenAwake(() => handsFree() || audio() !== "idle");
  const progress = createMemo(() => (audio() === "speaking" ? null : voiceProgress(props.messages, awaiting())));
  createEffect(progress, (value) => {
    if (value === null) return;
    const timer = setTimeout(() => {
      quiet();
      setError("The call ended after two minutes without an update. The reply will show up here.");
    }, 120_000);
    return () => clearTimeout(timer);
  });

  const hide = () => { if (document.hidden && (handsFree() || audio() !== "idle")) quiet(); };
  document.addEventListener("visibilitychange", hide);
  onCleanup(() => {
    disposed = true;
    quiet();
    document.removeEventListener("visibilitychange", hide);
  });
  createEffect(() => props.active, (active) => { if (!active && (handsFree() || audio() !== "idle")) quiet(); });
  createEffect(() => props.busy, (busy) => { if (!busy) setStopPrompt(false); });

  const failed = (e: unknown) => {
    quiet();
    setError(errorText(e));
  };

  let filePickToken = 0;
  const selectFile = async (selected: File) => {
    const pick = ++filePickToken;
    setFile(null);
    setError("");
    setResized(false);
    if (selected.size <= uploadLimit) return setFile(selected);
    if (selected.size > 32 * 1024 * 1024 || !/^image\/(jpeg|png|webp|heic|heif)$/i.test(selected.type)) {
      return setError("Choose a file up to 4 MB or a photo up to 32 MB.");
    }
    setResizing(true);
    try {
      const smaller = await smallerPhoto(selected);
      if (disposed || pick !== filePickToken) return;
      setFile(smaller);
      setResized(true);
    } catch (e) {
      if (!disposed && pick === filePickToken) setError(errorText(e));
    } finally {
      if (!disposed && pick === filePickToken) setResizing(false);
    }
  };

  const send = async (dictated?: string) => {
    const isDictated = dictated !== undefined;
    const rawText = isDictated ? dictated : props.draft.text;
    const body = rawText.trim();
    const selected = isDictated ? null : props.draft.file;
    const wasResized = isDictated ? false : props.draft.resized;
    // A photo still being made smaller goes with the next typed message, not with what's said.
    if ((!body && !selected) || sending() || (!isDictated && resizing()) || !props.active) return;
    if (!canSubmit(audio(), handsFree(), isDictated, !!selected)) return;
    const onCall = handsFree();
    const said = isDictated && props.quietCalls ? true : undefined;
    const id = ++version;
    if (onCall) {
      dropReply();
      if (!isDictated && audio() === "listening") void device("cancel").catch(() => {});
      if (audio() === "speaking") void device("silence").catch(() => {});
      setAudio("waiting");
    }
    const seq = props.claimSendSeq?.() ?? id;
    if (!isDictated) filePickToken++;
    const agent = props.familiar.id;
    setSending(true);
    setError("");
    let claimedDraft = false;
    try {
      const upload = selected ? await encodeFile(selected) : undefined;
      if (id !== version || disposed) return;
      // Keep the in-flight submission local to this mounted conversation and clear the shared
      // editable draft immediately so resets, hands-free turns, and chat switches never leave stale text.
      claimedDraft = true;
      if (!onCall) setPendingSubmission({ text: rawText, file: selected, resized: wasResized });
      if (!isDictated) {
        props.onDraftChange({ text: "", file: null, resized: false });
      }
      const sent = await api.post(agent, body, upload, said);
      if (said) {
        const heard = { agent, id: sent.id };
        // The call ended while this was on its way.
        if (disposed || id !== version) tellMac(heard, false);
        else unheard = heard;
      }
      if (disposed) return;
      setPendingSubmission(null);
      haptic("light");
      freshIds.add(sent.id);
      props.onSent(sent);
      if (textareaEl) textareaEl.style.height = "";
      stick = true;
      if (id === version && onCall) setAwaiting(sent.id);
    } catch (e) {
      const errMsg = errorText(e);
      const leaving = disposed || props.swipePhase === "committing";
      if (claimedDraft) {
        const submitted: QueuedFailedDraft = { text: rawText, file: selected, resized: wasResized, seq };
        if (!leaving) setPendingSubmission(null);
        // Always route claimed submission failures through App's epoch-aware recovery handler
        // so untouched recovered drafts sweep cleanly on reset and queued failures never overwrite each other.
        props.onSendFailed?.(submitted, errMsg);
      }
      if (id === version && !leaving) {
        quiet();
        if (!claimedDraft) setError(errMsg);
      }
    } finally {
      if (!disposed) setSending(false);
    }
  };

  const listen = async (continuous: boolean, since = Date.now()) => {
    if (!props.active || document.hidden || sending()) return quiet();
    const id = ++version;
    // A problem during a call stays up while it goes on.
    if (!handsFree()) setError("");
    setHandsFree(continuous);
    setAudio("listening");
    try {
      const words = (await device<string>("listen", { continuous, mic: mic() || undefined })).trim();
      if (id !== version || document.hidden) return;
      if (continuous && !words) {
        // Muted while it settled.
        if (muted()) return setAudio("idle");
        if (Date.now() - since < SILENCE_MS) return void listen(true, since);
        quiet();
        return setError("The call ended after two minutes of silence.");
      }
      if (!continuous) setAudio("idle");
      if (!words) return quiet();
      if (continuous && props.active) {
        await send(words);
      } else {
        setText((current) => [current.trimEnd(), words].filter(Boolean).join(" "));
        quiet();
      }
    } catch (e) {
      if (id === version) failed(e);
    }
  };

  const finish = async () => {
    const id = version;
    setAudio("finishing");
    try { await device("finish"); }
    catch (e) { if (id === version) failed(e); }
  };

  createEffect(() => audio() === "listening" && !handsFree(), (dictating) => {
    if (!dictating) return;
    const timer = setTimeout(() => void finish(), 60_000);
    return () => clearTimeout(timer);
  });
  createEffect(() => audio() === "finishing", (finishing) => {
    if (!finishing) return;
    const timer = setTimeout(() => failed(new Error("Dictation timed out. Nothing was sent.")), 8_000);
    return () => clearTimeout(timer);
  });

  const reply = createMemo(() => (awaiting() === null ? undefined : voiceAnswer(props.messages, awaiting()!, props.busy)));

  const speak = async (words: string) => {
    const id = ++version;
    setAudio("speaking");
    setError("");
    try {
      await device("speak", { text: words, voice: voice() || undefined, mic: (handsFree() && mic()) || undefined });
      if (id !== version) return;
      if (handsFree() && !muted()) void listen(true);
      else setAudio("idle");
    } catch (e) {
      if (id === version) failed(e);
    }
  };

  const speakChunk = async (words: string) => {
    const id = ++version;
    const said = unheard;
    reading = true;
    started = false;
    setAudio("speaking");
    setError("");
    try {
      await device("speak", { text: words, voice: voice() || undefined, mic: (handsFree() && mic()) || undefined }, () => {
        if (id !== version) return;
        started = true;
        hear();
      });
      if (id !== version) return;
      reading = false;
      setAudio("waiting");
      advance(reply());
    } catch (e) {
      if (id !== version) return;
      unheard = said;
      failed(e);
    }
  };

  const advance = (answer = reply()) => {
    if (answer === undefined) return;
    if (!answer || !handsFree() || !props.active || document.hidden) {
      quiet();
      setError("The call ended before the reply could be read aloud.");
      return;
    }
    hear(answer);
    if (reading) return;
    const next = answer.text.slice(spoken).trim();
    if (next) {
      spoken = answer.text.length;
      void speakChunk(next);
      return;
    }
    if (!answer.over) return;
    dropReply();
    if (handsFree() && !muted()) void listen(true);
    else setAudio("idle");
  };

  const interrupt = () => {
    dropReply();
    if (!muted()) return void listen(true);
    version++;
    void device("silence").catch(() => {});
    setAudio("idle");
  };

  const loadSound = async () => {
    try {
      const found = await device<Sound>("sound");
      if (!disposed) setSound(found);
    } catch {
      // Android and older iPhone apps have no choices to offer.
    }
  };

  const startCall = () => {
    haptic("medium");
    if (props.quietCalls) void api.startCall(props.familiar.id).catch(() => {});
    void loadSound();
    void listen(true);
  };

  const openOptions = () => {
    // The phone can only look for microphones while it isn't using one.
    const listening = audio() === "listening";
    if (listening) void device("cancel").catch(() => {});
    void loadSound();
    if (listening) void listen(true);
  };

  const endCall = () => {
    haptic("medium");
    quiet();
  };

  const mute = () => {
    const on = !muted();
    haptic("light");
    setMuted(on);
    if (on && audio() === "listening") {
      version++;
      dropReply();
      void device("cancel").catch(() => {});
      setAudio("idle");
    } else if (!on && audio() === "idle") void listen(true);
  };

  const pickMic = (id: string) => {
    saveMic(id);
    setMic(id);
    flush();
    if (audio() !== "listening") return;
    void device("cancel").catch(() => {});
    void listen(true);
  };

  const pickVoice = (id: string) => {
    saveVoice(props.familiar.id, id);
    setVoice(id);
    flush();
    if (audio() !== "listening" && audio() !== "idle") return;
    // Names say little about how a voice sounds.
    if (audio() === "listening") void device("cancel").catch(() => {});
    dropReply();
    void speak(`Hi, it’s ${props.familiar.name}. This is how I sound.`);
  };

  // The bar covers the top of the chat, which makes room for it.
  createEffect(handsFree, () => {
    if (stick) requestAnimationFrame(() => list && (list.scrollTop = list.scrollHeight));
  });

  createEffect(reply, (answer) => advance(answer));

  const stop = async () => {
    quiet();
    setStopPrompt(false);
    haptic("warning");
    try { await api.stop(props.familiar.id); }
    catch (e) { setError(errorText(e)); }
  };

  const fine = window.matchMedia("(pointer: fine)").matches;

  const swipeStyle = () => ({
    "--agent": props.familiar.avatar.color,
    "--swipe-x": String(props.swipeProgress ?? 0),
  });

  return (
    <section
      class={[
        "conversation",
        {
          entering: entering() && (props.swipePhase ?? "idle") === "idle",
          dragging: props.swipePhase === "dragging",
          committing: props.swipePhase === "committing",
          cancelling: props.swipePhase === "cancelling",
          "on-call": handsFree(),
        },
      ]}
      onAnimationEnd={() => setEntering(false)}
      aria-label={`Chat with ${props.familiar.name}`}
      style={swipeStyle()}
    >
      <div class="conversation-head">
        <button class="icon-button" aria-label="All familiars" onClick={goBack}>
          <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12.5 4.5 7 10l5.5 5.5" />
          </svg>
        </button>
        <FamiliarFace familiar={props.familiar} size={30} working={props.busy} />
        <div class="conversation-title">
          <h1>{props.familiar.name}</h1>
          <Show
            when={props.canPickModel && !props.offline}
            fallback={
              <p>
                {props.familiar.home && props.familiar.home.name + " · "}
                {props.offline
                  ? "Offline · Retrying"
                  : props.familiar.home?.online === false
                    ? "Offline"
                    : props.busy
                      ? "Working…"
                      : displayModel(props.familiar.model, props.familiar.provider)}
              </p>
            }
          >
            <ModelPicker familiar={props.familiar} busy={props.busy} onSaved={props.onFamiliarChanged} />
          </Show>
        </div>
        <Show when={props.busy && props.canStop}>
          <button class="ghost danger head-action" disabled={!props.active} onClick={() => setStopPrompt(true)}>Stop</button>
        </Show>
        <Show when={native && !props.busy && !handsFree() && audio() === "idle"}>
          <button class="icon-button call-start" aria-label={`Call ${props.familiar.name}`} disabled={!props.active || sending() || resizing()} onClick={startCall}>
            <CallIcon />
          </button>
        </Show>
      </div>
      <Show when={props.pendingCount > 0}>
        <button class="conversation-banner" onClick={props.onOpenInbox}>
          <span>{props.familiar.name} has {props.pendingCount === 1 ? "a request" : `${props.pendingCount} requests`} waiting</span>
          <span class="conversation-banner-action">Review ›</span>
        </button>
      </Show>
      <Show when={handsFree()}>
        <CallBar
          name={props.familiar.name}
          face={<FamiliarFace familiar={props.familiar} size={38} working={audio() === "waiting"} />}
          device="phone"
          phase={audio()}
          muted={muted()}
          sound={sound()}
          mic={mic()}
          voice={voice()}
          onTrack={() => (audio() === "speaking" ? interrupt() : void finish())}
          onMute={mute}
          onEnd={endCall}
          onOptions={openOptions}
          onMic={pickMic}
          onVoice={pickVoice}
        />
      </Show>
      <div
        class="messages"
        ref={list}
        onScroll={() => {
          stick = list.scrollHeight - list.scrollTop - list.clientHeight < 60;
          props.onScrollChange?.(list.scrollTop);
        }}
      >
        <Show when={props.historyError}>
          <p class="error-box" role="alert">{props.historyError}</p>
          <button class="ghost" onClick={props.retry}>Reload chat</button>
        </Show>
        <Show when={shown().length === 0 && !props.historyError}>
          <Show
            when={props.historyLoaded}
            fallback={<p class="messages-empty" role="status">Loading messages…</p>}
          >
            <p class="messages-empty">Say hello to {props.familiar.name}.</p>
          </Show>
        </Show>
        <For each={shownIds()}>
          {(id) => {
            const entry = () => byId().get(id);
            const m = () => entry()!.m;
            const prev = () => {
              const idx = entry()?.idx ?? 0;
              return idx > 0 ? shown()[idx - 1] : undefined;
            };
            const showStamp = () => {
              const p = prev();
              return !p || m().createdAt - p.createdAt > 15 * 60_000 || !sameDay(m().createdAt, p.createdAt);
            };
            const renderedHtml = createMemo(() =>
              m().role === "assistant" && m().status !== "streaming" && m().text
                ? renderMarkdown(m().text, { externalLinks: true })
                : "",
            );
            const fromLive = !!props.liveIds?.has(id);
            if (fromLive) props.liveIds?.delete(id);
            const fresh = freshIds.has(id) || fromLive || (seededHistory && !knownIds.has(id) && !props.seenIds?.has(id));
            knownIds.add(id);
            return (
              <Show when={entry()}>
                <>
                  <Show when={showStamp()}>
                    <div class="message-stamp">{formatStamp(m().createdAt)}</div>
                  </Show>
                  <div class={["bubble", m().role, { streaming: m().status === "streaming", fresh }]}>
                    <For each={m().attachments}>{(a) => <p class="file-name">{a.name} · {Math.ceil(a.size / 1024)} KB</p>}</For>
                    <Show
                      when={m().role === "assistant" && m().status !== "streaming" && m().text}
                      fallback={
                        <div class="bubble-plain">
                          {m().text || (m().status === "streaming" ? "…" : "")}
                        </div>
                      }
                    >
                      <div class="bubble-md" innerHTML={renderedHtml()} />
                    </Show>
                    <Show when={messageStatus(m().status)}>{(status) => <p class="hint">{status()}</p>}</Show>
                    <Show when={native && m().role === "assistant" && m().status === "done" && m().text && audio() === "idle" && !handsFree()}>
                      <Show when={callNumber(m().text)}>
                        {(number) => <a class="dial-number" href={`tel:${number()}`}>Open Phone for {number()}</a>}
                      </Show>
                      <button class="read-aloud" disabled={!props.active || sending()} onClick={() => void speak(m().text)}>Read aloud</button>
                    </Show>
                  </div>
                </>
              </Show>
            );
          }}
        </For>
      </div>
      <div class="composer-tools">
        <Show when={stopPrompt()}>
          <div class="speech-controls">
            <span>Stop this turn and cancel queued messages?</span>
            <button class="ghost" onClick={() => setStopPrompt(false)}>Keep going</button>
            <button class="ghost danger" disabled={!props.active} onClick={() => void stop()}>Stop turn</button>
          </div>
        </Show>
        <Show when={!handsFree() && audio() !== "idle"}>
          <div class="speech-controls" role="status">
            <span>{recording() ? "Listening…" : "Reading aloud"}</span>
            <Show when={recording()}>
              <button class="ghost" disabled={audio() === "finishing"} onClick={() => void finish()}>Done</button>
            </Show>
            <button class="ghost" onClick={() => quiet()}>{recording() ? "Cancel" : "Stop reading"}</button>
          </div>
        </Show>
        <Show when={resizing()}><p class="hint" role="status">Making a smaller copy…</p></Show>
        <Show when={file()}>{(selected) => (
          <div class="speech-controls"><span class="file-name">{selected().name}{resized() ? " · Smaller JPEG copy" : ""}</span>
            <button type="button" class="ghost" disabled={sending()} onClick={() => { filePickToken++; setFile(null); }}>Remove</button>
          </div>
        )}</Show>
        <Show when={props.failedSend?.drafts[0]}>
          {(head) => {
            const count = () => props.failedSend?.drafts.length ?? 1;
            const fileConflict = () => !!(file() && head().file);
            const hasFailedText = () => head().text.trim().length > 0;
            const suffix = () => (count() > 1 ? ` (1 of ${count()})` : "");
            return (
              <div class="speech-controls" role="status">
                <span>
                  {!hasFailedText() && head().file
                    ? `Previous attachment (${head().file!.name}) didn't send.${suffix()}`
                    : fileConflict()
                      ? `Previous message (${head().file!.name}) didn't send.${suffix()}`
                      : `Previous message didn't send.${suffix()}`}
                </span>
                <Show when={fileConflict() && hasFailedText()}>
                  <button
                    type="button"
                    class="ghost"
                    disabled={resizing() || sending()}
                    onClick={() => props.onRestoreFailedSend?.("text-only")}
                  >
                    Restore text
                  </button>
                </Show>
                <button
                  type="button"
                  class="ghost"
                  disabled={resizing() || sending()}
                  onClick={() => {
                    filePickToken++;
                    props.onRestoreFailedSend?.(fileConflict() ? "replace" : "keep");
                  }}
                >
                  {fileConflict()
                    ? "Replace file"
                    : !hasFailedText() && head().file
                      ? "Restore file"
                      : count() > 1
                        ? `Restore 1 of ${count()}`
                        : "Restore"}
                </button>
                <button type="button" class="ghost" onClick={() => props.onClearFailedSend?.()}>Dismiss</button>
              </div>
            );
          }}
        </Show>
      </div>
      <Show when={error() || props.failedSend?.error}>
        {(msg) => (
          <p class="error-box composer-error" role="alert">
            {msg()}
          </p>
        )}
      </Show>
      <form
        class="composer"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <Show when={props.familiar.acceptsFiles}>
          <input type="file" hidden ref={picker} onChange={(e) => {
            const selected = e.currentTarget.files?.[0];
            e.currentTarget.value = "";
            if (selected) void selectFile(selected);
          }} />
          <button type="button" class="compose-icon" aria-label="Attach a photo or file" disabled={sending() || resizing() || dictating()} onClick={() => picker.click()}>
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>
        </Show>
        <textarea
          ref={textareaEl}
          disabled={(sending() && !handsFree()) || resizing() || dictating()}
          maxlength={MAX_MESSAGE_CHARS}
          rows={1}
          aria-label={`Message ${props.familiar.name}`}
          placeholder={props.familiar.name.length > 18 ? "Message" : `Message ${props.familiar.name}`}
          value={text()}
          onInput={(e) => {
            if (error()) setError("");
            setText(e.currentTarget.value);
            syncComposerHeight();
          }}
          onKeyDown={(e) => {
            if (fine && e.key === "Enter" && !e.shiftKey && !e.isComposing) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <Show when={native && !recording() && !handsFree()}>
          <button type="button" class="compose-icon" aria-label="Dictate message" disabled={sending() || resizing() || !props.active} onClick={() => void listen(false)}>
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
              <rect x="9" y="2" width="6" height="13" rx="3" />
              <path d="M5 11a7 7 0 0 0 14 0m-7 7v4m-4 0h8" />
            </svg>
          </button>
        </Show>
        <button type="submit" class="primary send" aria-label="Send" disabled={!props.active || (!text().trim() && !file()) || sending() || resizing() || !canSubmit(audio(), handsFree(), false, !!file())}>
          <svg width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M10 16V4M5 9l5-5 5 5" />
          </svg>
        </button>
      </form>
    </section>
  );
}
