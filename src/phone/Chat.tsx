import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, type Familiar, type Message } from "./api";
import { device, keepScreenAwake, native } from "./native";
import { type AudioPhase, callNumber, canSubmit, encodeFile, messageStatus, smallerPhoto, timeAgo, uploadLimit, voiceAnswer, voiceProgress } from "./logic";
import { FamiliarFace } from "./Face";

export function ChatList(props: { familiars: Familiar[]; busy: string[]; onOpen: (id: string) => void }) {
  return (
    <section class="page" aria-label="Chat">
      <h1 class="page-title">Chat</h1>
      <Show when={props.familiars.length === 0}>
        <div class="empty">
          <p class="empty-title">No familiars yet</p>
          <p>Create one on this Mac or turn on Linked chat for this phone in your Mac’s Phone settings.</p>
        </div>
      </Show>
      <ul class="familiars">
        <For each={[...props.familiars].sort((a, b) => (b.recent?.createdAt ?? 0) - (a.recent?.createdAt ?? 0))}>
          {(f) => (
            <li>
              <button class="familiar-row" disabled={f.home?.online === false} aria-label={`Chat with ${f.name}`} onClick={() => props.onOpen(f.id)} style={{ "--agent": f.avatar.color }}>
                <FamiliarFace familiar={f} size={44} working={props.busy.includes(f.id)} />
                <span class="familiar-text">
                  <span class="row-summary">
                    <span class="familiar-name">{f.name}</span>
                    <Show when={f.recent}>{(last) => <span class="hint">{timeAgo(last().createdAt)}</span>}</Show>
                  </span>
                  <span class="familiar-meta">{f.home && f.home.name + " · "}{f.home?.online === false ? "Offline" : props.busy.includes(f.id) ? "Working…" :
                    f.recent ? (messageStatus(f.recent.status) ? messageStatus(f.recent.status) + " · " : f.recent.role === "user" ? "You · " : "") + (f.recent.text || "Attachment") : f.model || f.provider}</span>
                </span>
                <span class="chevron" aria-hidden="true">
                  ›
                </span>
              </button>
            </li>
          )}
        </For>
      </ul>
    </section>
  );
}

const VISIBLE_ROLES = new Set<Message["role"]>(["user", "assistant", "error"]);

export function Conversation(props: { familiar: Familiar; canStop: boolean; active: boolean; historyError: string; retry: () => void; messages: Message[]; busy: boolean; onBack: () => void; onSent: (m: Message) => void }) {
  const [text, setText] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [file, setFile] = createSignal<File | null>(null);
  const [resizing, setResizing] = createSignal(false);
  const [resized, setResized] = createSignal(false);
  const [stopPrompt, setStopPrompt] = createSignal(false);
  const [audio, setAudio] = createSignal<AudioPhase>("idle");
  const [handsFree, setHandsFree] = createSignal(false);
  const [explain, setExplain] = createSignal(false);
  const [awaiting, setAwaiting] = createSignal<number | null>(null);
  const recording = () => audio() === "listening" || audio() === "finishing";
  let version = 0;
  let disposed = false;
  let picker!: HTMLInputElement;
  let list!: HTMLDivElement;
  let stick = true;
  const shown = () => props.messages.filter((m) => VISIBLE_ROLES.has(m.role) && (m.text || m.attachments?.length || m.status !== "done"));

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

  const quiet = () => {
    version++;
    if (recording()) void device("cancel").catch(() => {});
    if (audio() === "speaking") void device("silence").catch(() => {});
    setAudio("idle");
    setHandsFree(false);
    setAwaiting(null);
    setExplain(false);
  };

  keepScreenAwake(() => handsFree() || audio() !== "idle");
  const progress = createMemo(() => voiceProgress(props.messages, awaiting()));
  createEffect(progress, (value) => {
    if (value === null) return;
    const timer = setTimeout(() => {
      quiet();
      setError("Voice chat ended after two minutes without an update. The reply will still appear here.");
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

  const selectFile = async (selected: File) => {
    setExplain(false);
    setFile(null);
    setError("");
    setResized(false);
    if (selected.size <= uploadLimit) return setFile(selected);
    if (selected.size > 32 * 1024 * 1024 || !/^image\/(jpeg|png|webp|heic|heif)$/i.test(selected.type)) {
      return setError("Choose a file up to 4 MB or a photo up to 32 MB.");
    }
    setResizing(true);
    try {
      setFile(await smallerPhoto(selected));
      setResized(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setResizing(false);
    }
  };

  const send = async (dictated?: string) => {
    const body = (dictated ?? text()).trim();
    const selected = file();
    if ((!body && !selected) || sending() || resizing() || !props.active) return;
    if (!canSubmit(audio(), handsFree(), dictated !== undefined, !!selected)) return;
    const id = ++version;
    const agent = props.familiar.id;
    setSending(true);
    setError("");
    try {
      const upload = selected ? await encodeFile(selected) : undefined;
      if (id !== version) return;
      const sent = await api.post(agent, body, upload);
      if (disposed) return;
      props.onSent(sent);
      setText("");
      setFile(null);
      stick = true;
      if (id === version && handsFree()) {
        setAudio("waiting");
        setAwaiting(sent.id);
      }
    } catch (e) {
      if (id === version) failed(e);
    } finally {
      setSending(false);
    }
  };

  const listen = async (continuous: boolean) => {
    if (!props.active || document.hidden || sending() || (continuous && (props.busy || file() || text().trim()))) return quiet();
    const id = ++version;
    setExplain(false);
    setHandsFree(continuous);
    setError("");
    setAudio("listening");
    try {
      const words = (await device<string>("listen", { continuous })).trim();
      if (id !== version || document.hidden) return;
      setAudio("idle");
      if (!words) return quiet();
      setText((current) => [current.trimEnd(), words].filter(Boolean).join(" "));
      if (continuous && props.active && !props.busy) await send(words);
      else quiet();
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

  const speak = async (words: string) => {
    const id = ++version;
    setAudio("speaking");
    setError("");
    try {
      await device("speak", { text: words });
      if (id !== version) return;
      if (handsFree()) void listen(true);
      else setAudio("idle");
    } catch (e) {
      if (id === version) failed(e);
    }
  };

  createEffect(
    () => awaiting() === null ? undefined : voiceAnswer(props.messages, awaiting()!, props.busy),
    (answer) => {
      if (answer === undefined) return;
      setAwaiting(null);
      if (answer && handsFree() && props.active && !document.hidden) void speak(answer);
      else quiet();
    },
  );

  const stop = async () => {
    quiet();
    setStopPrompt(false);
    try { await api.stop(props.familiar.id); }
    catch (e) { setError(errorText(e)); }
  };

  const fine = window.matchMedia("(pointer: fine)").matches;

  return (
    <section class="conversation" aria-label={`Chat with ${props.familiar.name}`} style={{ "--agent": props.familiar.avatar.color }}>
      <div class="conversation-head">
        <button class="icon-button" aria-label="All familiars" onClick={props.onBack}>
          <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12.5 4.5 7 10l5.5 5.5" />
          </svg>
        </button>
        <FamiliarFace familiar={props.familiar} size={28} working={props.busy} />
        <div class="conversation-title">
          <h1>{props.familiar.name}</h1>
          <p>{props.familiar.home && props.familiar.home.name + " · "}{props.familiar.home?.online === false ? "Offline" : props.busy ? "Working…" : props.familiar.model || props.familiar.provider}</p>
        </div>
        <Show when={props.busy && props.canStop}>
          <button class="ghost danger" disabled={!props.active} onClick={() => setStopPrompt(true)}>Stop</button>
        </Show>
        <Show when={native && !props.busy && !handsFree() && audio() === "idle"}>
          <button class="ghost" disabled={!props.active || sending() || resizing() || !!text().trim() || !!file()} onClick={() => setExplain(!explain())}>Voice chat</button>
        </Show>
      </div>
      <div
        class="messages"
        ref={list}
        onScroll={() => {
          stick = list.scrollHeight - list.scrollTop - list.clientHeight < 60;
        }}
      >
        <Show when={props.historyError}>
          <p class="error-box" role="alert">{props.historyError}</p>
          <button class="ghost" onClick={props.retry}>Reload chat</button>
        </Show>
        <Show when={shown().length === 0 && !props.historyError}>
          <p class="messages-empty">Say hello to {props.familiar.name}.</p>
        </Show>
        <For each={shown()}>
          {(m) => (
            <div class={["bubble", m.role, { streaming: m.status === "streaming" }]}>
              <For each={m.attachments}>{(a) => <p class="file-name">{a.name} · {Math.ceil(a.size / 1024)} KB</p>}</For>
              {m.text || (m.status === "streaming" ? "…" : "")}
              <Show when={messageStatus(m.status)}>{(status) => <p class="hint">{status()}</p>}</Show>
              <Show when={native && m.role === "assistant" && m.status === "done" && m.text && audio() === "idle" && !handsFree()}>
                <Show when={callNumber(m.text)}>
                  {(number) => <a class="dial-number" href={`tel:${number()}`}>Open Phone for {number()}</a>}
                </Show>
                <button class="read-aloud" disabled={!props.active || sending()} onClick={() => void speak(m.text)}>Read aloud</button>
              </Show>
            </div>
          )}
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
        <Show when={explain()}>
          <div class="speech-controls">
            <span>Pause to send each transcript automatically. Grimoire reads the reply and listens again while you stay in this chat.</span>
            <button class="ghost" onClick={quiet}>Cancel</button>
            <button class="primary" disabled={!props.active || props.busy} onClick={() => void listen(true)}>Start voice chat</button>
          </div>
        </Show>
        <Show when={handsFree() || audio() !== "idle"}>
          <div class="speech-controls" role="status">
            <span>{recording() ? "Listening…" : audio() === "speaking" ? "Reading aloud" : "Waiting for a reply…"}</span>
            <Show when={recording()}>
              <button class="ghost" disabled={audio() === "finishing"} onClick={() => void finish()}>Done</button>
            </Show>
            <Show when={audio() === "speaking" && handsFree()}>
              <button class="ghost" onClick={() => void listen(true)}>Interrupt</button>
            </Show>
            <button class="ghost" onClick={quiet}>{handsFree() ? "End voice chat" : recording() ? "Cancel" : "Stop reading"}</button>
          </div>
        </Show>
        <Show when={resizing()}><p class="hint" role="status">Making a smaller copy…</p></Show>
        <Show when={file()}>{(selected) => (
          <div class="speech-controls"><span class="file-name">{selected().name}{resized() ? " · Smaller JPEG copy" : ""}</span>
            <button class="ghost" disabled={sending()} onClick={() => setFile(null)}>Remove</button>
          </div>
        )}</Show>
      <Show when={error()}>
        <p class="error-box composer-error" role="alert">
          {error()}
        </p>
      </Show>
      </div>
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
          <button type="button" class="compose-icon" aria-label="Attach a photo or file" disabled={sending() || resizing() || handsFree() || recording()} onClick={() => picker.click()}>
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>
        </Show>
        <textarea
          disabled={sending() || resizing() || handsFree() || recording()}
          maxlength={20000}
          rows={1}
          aria-label={`Message ${props.familiar.name}`}
          placeholder={`Message ${props.familiar.name}`}
          value={text()}
          onInput={(e) => {
            setExplain(false);
            setText(e.currentTarget.value);
            e.currentTarget.style.height = "auto";
            e.currentTarget.style.height = `${Math.min(e.currentTarget.scrollHeight, 160)}px`;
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
