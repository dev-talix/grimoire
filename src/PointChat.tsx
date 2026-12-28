import { invoke } from "@tauri-apps/api/core";
import { createSignal, flush, For, onCleanup, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import { api, errorText, isTextOnly, onMountAsync, type Agent } from "./api";
import { MAX_FILES } from "./attachments";
import { inkFor } from "./avatar";
import { listenOnce } from "./call";
import type { ComputerPermissions, SettingsPane } from "./computer";
import { CloseIcon, MicIcon, SendIcon, StopIcon } from "./icons";
import { isRemote } from "./linked";
import { dragBox, fit, pointMessage, sameBox, type Box, type Point, type Selection, type Target } from "./point";
import { pickAgent } from "./quick";
import "./point.css";

interface Picker extends Point {
  permissions: ComputerPermissions;
  images: boolean;
}

const at = (p: Point) => ({ left: p.x + "px", top: p.y + "px" });
const outline = (r: Box) => ({ ...at(r), width: r.width + "px", height: r.height + "px" });
const here = (e: PointerEvent) => ({ x: e.clientX, y: e.clientY });
const clip = (r: Box) => fit(r, innerWidth, innerHeight);
const acceptsImages = (agent: Agent) => !agent.host && !isTextOnly(agent.provider);

/** The picker is a transparent window. A click here never reaches the control underneath. */
export default function PointChat() {
  const [agents, setAgents] = createSignal<Agent[]>([]);
  const [agentId, setAgentId] = createSignal<string | null>(null);
  const agent = () => agents().find((a) => a.id === agentId());
  const [permissions, setPermissions] = createSignal<ComputerPermissions>();
  const [images, setImages] = createSignal(true);
  const capture = () => images() && permissions()?.screenRecording;
  const [cursor, setCursor] = createSignal<Point>({ x: 0, y: 0 });
  const [hover, setHover] = createSignal<Target | null>(null);
  const [drag, setDrag] = createSignal<Box | null>(null);
  const [picks, setPicks] = createSignal<Selection[]>([]);
  const [more, setMore] = createSignal(false);
  const [anchor, setAnchor] = createSignal<Point>({ x: 0, y: 0 });
  const [draft, setDraft] = createSignal("");
  const [listening, setListening] = createSignal(false);
  const [pending, setPending] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [error, setError] = createSignal("");
  const locked = () => pending() || sending() || listening();
  const picking = () => !!agent() && (!picks().length || more()) && !locked();
  let input: HTMLInputElement | undefined;
  let start: Point | undefined;
  let queued: Point | undefined;
  let probing = false;
  let editingShortcut = false;
  let alive = true;
  let sent = false;

  const cancel = async () => {
    await invoke("point_cancel").catch((e) => setError(errorText(e)));
  };
  const settings = async (pane: SettingsPane) => {
    try {
      await invoke("computer_open_settings", { pane });
      await cancel();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const targetAt = async (p: Point): Promise<Target> => {
    const hit = await invoke<Target | null>("point_target", { ...p });
    if (hit?.secure) throw new Error("Password fields can't be selected.");
    const box = hit && hit.width && hit.height && clip(hit);
    if (hit && box) return { ...hit, ...box };
    // Apps with no accessible element still get a visible, bounded click target.
    const area = clip({ x: p.x - 160, y: p.y - 90, width: 320, height: 180 });
    if (!area) throw new Error("Pick an area inside this display.");
    return { ...area, app: hit?.app || "Screen", icon: hit?.icon, text: "" };
  };

  // Coalesce mouse moves while the other app is answering. Never queue a trail of AX lookups.
  const probe = async (p: Point) => {
    queued = p;
    if (probing) return;
    probing = true;
    try {
      while (queued && alive) {
        const next = queued;
        queued = undefined;
        const hit = await targetAt(next).catch(() => null);
        const { x, y } = cursor();
        if (!start && picking() && (!queued || (hit && x >= hit.x && x < hit.x + hit.width && y >= hit.y && y < hit.y + hit.height))) {
          setHover(hit);
        }
      }
    } finally {
      probing = false;
    }
  };

  onMountAsync(async (keep) => {
    const key = (e: KeyboardEvent) => {
      if (e.type === "keydown" && e.key === "Escape" && !e.isComposing && !e.repeat) {
        e.preventDefault();
        void cancel();
      }
      // Command alone may start a keyboard shortcut. Only a pointer gesture starts another pick.
      if (e.key === "Meta" || e.metaKey) {
        editingShortcut = e.key !== "Meta";
        if (more()) {
          setMore(false);
          setHover(null);
        }
      }
    };
    const blur = () => {
      editingShortcut = false;
      setMore(false);
      start = undefined;
      setDrag(null);
    };
    window.addEventListener("keydown", key);
    window.addEventListener("keyup", key);
    window.addEventListener("blur", blur);
    keep(() => {
      alive = false;
      window.removeEventListener("keydown", key);
      window.removeEventListener("keyup", key);
      window.removeEventListener("blur", blur);
    });
    try {
      const [info, list, saved] = await Promise.all([invoke<Picker>("point_info"), api.listAgents(), api.quickAgent()]);
      const local = list.filter((a) => !isRemote(a));
      setAgents(local);
      setAgentId(pickAgent(local.map((a) => a.id), saved));
      setPermissions(info.permissions);
      setImages(info.images);
      setCursor({ x: info.x, y: info.y });
      flush();
      if (local.length) void probe(cursor());
    } catch (e) {
      setError(errorText(e));
    }
  });

  const move = (e: PointerEvent) => {
    if (!agent() || locked()) return;
    const p = here(e);
    setCursor(p);
    if (start) return setDrag(dragBox(start, p));
    const add = e.metaKey && !editingShortcut && e.buttons === 0;
    setMore(add);
    if (!picks().length || add) void probe(p);
  };
  const down = (e: PointerEvent & { currentTarget: HTMLElement }) => {
    if (e.button !== 0 || locked() || !agent()) return;
    if (picks().length && !e.metaKey) {
      input?.focus();
      return;
    }
    e.preventDefault();
    start = here(e);
    queued = undefined;
    e.currentTarget.setPointerCapture(e.pointerId);
    setError("");
  };
  const remove = (pick: Selection) => {
    setPicks((list) => list.filter((p) => p !== pick));
    setError("");
    requestAnimationFrame(() => input?.focus());
  };
  const up = async (e: PointerEvent) => {
    if (!start || e.button !== 0) return;
    const p = start;
    start = undefined;
    const region = dragBox(p, here(e));
    setDrag(null);
    setPending(true);
    setHover(null);
    try {
      const box = region && clip(region);
      const hit: Target = box ? { ...box, app: "Screen region", text: "" } : await targetAt(p);
      const duplicate = picks().find((pick) => sameBox(hit, pick));
      if (duplicate) return remove(duplicate);
      if (picks().length >= MAX_FILES) throw new Error(`Pick up to ${MAX_FILES} items.`);
      let image: File | undefined;
      if (capture()) {
        const { x, y, width, height } = hit;
        const bytes = await invoke<ArrayBuffer>("point_capture", { x, y, width, height });
        image = new File([bytes], hit.app + ".jpg", { type: "image/jpeg" });
      } else if (!hit.text && !images()) {
        throw new Error("Images need macOS 14 or later. Pick an item that has readable text.");
      } else if (!hit.text) {
        throw new Error("This selection has no readable text. Allow Screen Recording to share an image.");
      }
      setPicks((list) => [...list, { ...hit, image }]);
      setAnchor({ x: Math.max(8, Math.min(p.x - 44, innerWidth - 424)), y: Math.max(8, Math.min(p.y + 12, innerHeight - 118)) });
    } catch (e) {
      setError(errorText(e));
    } finally {
      setPending(false);
      requestAnimationFrame(() => input?.focus());
    }
  };

  const dictate = async () => {
    if (listening()) return invoke("call_send_now").catch((e) => setError(errorText(e)));
    setListening(true);
    setError("");
    try {
      const words = await listenOnce();
      if (words) setDraft((text) => [text.trimEnd(), words].filter(Boolean).join(" "));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setListening(false);
      input?.focus();
    }
  };

  const send = async () => {
    const to = agent();
    if (!to || locked() || !draft().trim() || sent) return;
    setSending(true);
    setError("");
    try {
      const { text, images } = pointMessage(draft(), picks(), acceptsImages(to));
      const tokens: string[] = [];
      for (const image of images) tokens.push((await api.stageAttachment(image)).token);
      await api.sendMessage(to.id, text, tokens);
      sent = true;
      await invoke("point_finish", { agentId: to.id, ...anchor() });
    } catch (e) {
      if (sent) setError("Sent. Open Quick Ask to see the reply.");
      else {
        setError(errorText(e));
        setSending(false);
      }
    }
  };

  const face = () => agent()?.avatar;
  const color = () => face()?.color;
  const hint = () => {
    const p = cursor();
    return at({ x: p.x + (p.x + 286 < innerWidth ? 14 : -276), y: p.y + (p.y + 56 < innerHeight ? 15 : -44) });
  };
  const missingText = () => picks().some((p) => !p.text.trim());
  return (
    <div class="point" onPointerMove={move} style={color() ? { "--agent": color()!, "--agent-ink": inkFor(color()!) } : undefined}>
      <div class={["point-canvas", { picking: picking(), dragging: !!drag() }]} onPointerDown={down} onPointerUp={up}
        onPointerCancel={() => { start = undefined; setDrag(null); }} onContextMenu={(e) => e.preventDefault()} />
      <Show when={picking() && !drag() && hover()}>{(item) => <Highlight item={item()} />}</Show>
      <Show when={drag()}>{(box) => <div class="point-box" style={outline(box())} />}</Show>
      <For each={picks()}>{(item) =>
        <Highlight item={item} remove={() => remove(item)} disabled={locked()} image={agent() && acceptsImages(agent()!) ? item.image : undefined} />
      }</For>
      <Show when={picking() && !drag()}>
        <svg class="point-pointer" style={at(cursor())} viewBox="0 0 24 24" aria-hidden="true">
          <path d="M2 2 21 9 12 12 9 21Z" fill="var(--agent)" stroke="white" stroke-width="1.6" stroke-linejoin="round" />
        </svg>
        <div class="point-hint" style={hint()}>
          <Show when={face()}>{(avatar) => <BotAvatar avatar={avatar()} size={26} alive={false} />}</Show>
          <span>{picks().length ? "Click to add or remove" : "Click to pick or drag an area"}</span>
        </div>
      </Show>
      <Show when={picks().length > 0 && agent()}>{(to) =>
        <div class="point-bar" style={at(anchor())}>
          <form onSubmit={(e) => { e.preventDefault(); void send(); }}>
            <label title={`Ask ${to().name}`}>
              <BotAvatar avatar={to().avatar} size={30} alive={false} />
              <select aria-label="Ask a familiar" value={agentId() ?? ""} disabled={locked()} onChange={(e) => setAgentId(e.currentTarget.value)}>
                <For each={agents()}>{(a) => <option value={a.id}>{a.name}</option>}</For>
              </select>
            </label>
            <input ref={input} aria-label={`Message ${to().name}`} disabled={sending()} autocomplete="off"
              placeholder={listening() ? "Listening…" : `Ask ${to().name} · ⌘ to pick more`}
              value={draft()} onInput={(e) => setDraft(e.currentTarget.value)} />
            <button type="button" class={["icon-button mic", { listening: listening() }]}
              aria-label={listening() ? "Finish dictation" : "Dictate a question"} title={listening() ? "Finish dictation" : "Dictate a question"}
              disabled={pending() || sending()} onClick={dictate}>
              <Show when={listening()} fallback={<MicIcon />}><StopIcon /></Show>
            </button>
            <button type="submit" class="round-button send" aria-label="Send" title="Send" disabled={locked() || !draft().trim() || (!acceptsImages(to()) && missingText())}><SendIcon /></button>
          </form>
          <Show when={!acceptsImages(to()) || !capture()}>
            <p class="point-caption">{missingText() ? "Choose a familiar that accepts images." : to().name + " will only receive the selected text."}</p>
          </Show>
        </div>
      }</Show>
      <Show when={error() || pending() || (permissions() && (!agent() || !permissions()!.accessibility || (images() && !permissions()!.screenRecording)))}>
        <div class="point-notice" role="status">
          <span>{error() || (pending() ? "Picking…" : !agent() ? "Summon a familiar in Grimoire first." : "Allow access for more selection options.")}</span>
          <Show when={agent() && !permissions()?.accessibility}>
            <button class="ghost small" onClick={() => settings("accessibility")}>Accessibility for hover</button>
          </Show>
          <Show when={agent() && images() && !permissions()?.screenRecording}>
            <button class="ghost small" onClick={() => settings("screenRecording")}>Screen Recording for images</button>
          </Show>
          <button class="icon-button" aria-label="Cancel Point and Chat" onClick={cancel}><CloseIcon /></button>
        </div>
      </Show>
    </div>
  );
}

function Highlight(props: { item: Target; image?: File; remove?: () => void; disabled?: boolean }) {
  const item = () => props.item;
  const y = () => item().y > 42 ? item().y - 38 : Math.min(innerHeight - 38, item().y + item().height + 4);
  const x = () => Math.max(4, Math.min(innerWidth - 368, item().x));
  return (
    <>
      <Show when={props.image} keyed>{(file) => {
        const url = URL.createObjectURL(file);
        onCleanup(() => URL.revokeObjectURL(url));
        return <img class="point-still" style={outline(item())} src={url} alt={`Selected area of ${item().app}`} />;
      }}</Show>
      <div class={["point-box", { locked: !!props.remove }]} style={outline(item())} />
      <div class={["point-source", { locked: !!props.remove }]} style={at({ x: x(), y: y() })}>
        <Show when={item().icon}><img alt="" src={`data:image/png;base64,${item().icon}`} /></Show>
        <strong>{item().app}</strong>
        <span title={item().text}>{item().text || "Selection"}</span>
        <Show when={props.remove}>
          <button type="button" aria-label={`Remove ${item().app}`} disabled={props.disabled} onClick={props.remove}><CloseIcon /></button>
        </Show>
      </div>
    </>
  );
}
