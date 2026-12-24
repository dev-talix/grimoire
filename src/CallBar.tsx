import { For, Show, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { GearIcon, MicIcon } from "./icons";
import type { AudioPhase, Sound } from "./phone/logic";
import "./call.css";

const HANDSET = "M4.5 1.5a3 3 0 0 0-3 3v2.25c0 8.7 7.05 15.75 15.75 15.75h2.25a3 3 0 0 0 3-3v-1.37c0-.86-.59-1.61-1.42-1.82l-4.42-1.1a1.88 1.88 0 0 0-1.96.69l-.97 1.29a.32.32 0 0 1-.35.13 11.3 11.3 0 0 1-6.7-6.7.32.32 0 0 1 .13-.35l1.29-.97c.59-.44.87-1.2.69-1.96l-1.1-4.42A1.88 1.88 0 0 0 5.87 1.5H4.5Z";

export const CallIcon = () => (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
    <path d={HANDSET} />
  </svg>
);

/** The bar over the chat during a call: who it's with, whose turn it is, and the controls. */
export function CallBar(props: {
  name: string;
  face: JSX.Element;
  device: "phone" | "Mac";
  phase: AudioPhase;
  muted: boolean;
  /** Null when this device can't switch microphones or voices. */
  sound: Sound | null;
  mic: string;
  voice: string;
  onTrack: () => void;
  onMute: () => void;
  onEnd: () => void;
  onOptions: () => void;
  onMic: (id: string) => void;
  onVoice: (id: string) => void;
}) {
  const [options, setOptions] = createSignal(false);
  const listening = () => props.phase === "listening" || props.phase === "finishing";
  const state = () => (listening() ? "Listening" : props.phase === "speaking" ? `${props.device === "Mac" ? "Click" : "Tap"} to interrupt` : props.phase === "waiting" ? "Thinking…" : "Muted");
  const action = () => (props.phase === "listening" ? "Send now" : props.phase === "speaking" ? "Interrupt" : undefined);
  return (
    <div class={["call", { open: options() }]} role="group" aria-label={`Call with ${props.name}`}>
      <div class="call-bar">
        {props.face}
        <div class="call-middle">
          <button type="button" class="call-track" aria-label={action() ?? "Call"} disabled={!action()} onClick={props.onTrack}>
            <span class={["call-line", listening() ? "listening" : props.phase]} />
          </button>
          <span class="call-state" role="status">{state()}</span>
        </div>
        <Show when={props.sound}>
          <button type="button" class="call-button" aria-label="Microphone and voice" aria-expanded={options() ? "true" : "false"}
            onClick={() => { if (!options()) props.onOptions(); setOptions(!options()); }}>
            <GearIcon />
          </button>
        </Show>
        <button type="button" class={["call-button", { muted: props.muted }]} aria-label="Mute" aria-pressed={props.muted ? "true" : "false"} onClick={props.onMute}>
          <MicIcon />
        </button>
        <button type="button" class="call-button end" aria-label="End call" onClick={props.onEnd}>
          <CallIcon />
        </button>
      </div>
      <Show when={options() && props.sound}>
        <div class="call-options">
          <label class="field">
            <span>Microphone</span>
            <select value={props.mic} onChange={(e) => props.onMic(e.currentTarget.value)}>
              <option value="">Automatic</option>
              <For each={props.sound!.mics}>{(m) => <option value={m.id}>{m.name}</option>}</For>
            </select>
          </label>
          <label class="field">
            <span>{props.name}’s voice</span>
            <select value={props.voice} onChange={(e) => props.onVoice(e.currentTarget.value)}>
              <option value="">{props.device === "Mac" ? "Mac’s" : "Phone’s"} default</option>
              <For each={props.sound!.voices}>{(v) => <option value={v.id}>{v.name}</option>}</For>
            </select>
          </label>
          <p class="hint">Download more voices under Accessibility in {props.device === "Mac" ? "System Settings" : "your phone’s Settings"}.</p>
        </div>
      </Show>
    </div>
  );
}
