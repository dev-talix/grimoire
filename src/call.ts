import { Channel, invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal, flush, onCleanup } from "solid-js";
import { errorText, onEvent, type Agent, type Message } from "./api";
import { voiceAnswer, voiceProgress, type AudioPhase, type Sound } from "./phone/logic";

/** How long a call stays open without a word, or without news of a reply. */
const SILENCE_MS = 120_000;
const MIC_KEY = "grimoire.call.mic";
const voiceKey = (agentId: string) => `grimoire.call.voice.${agentId}`;

/** One thing said: empty when nobody spoke, null when it was cancelled. */
const listenOnce = (mic: string) =>
  new Promise<string | null>((resolve, reject) => {
    const heard = new Channel<{ Ok: string | null } | { Err: string }>((said) => ("Ok" in said ? resolve(said.Ok) : reject(said.Err)));
    invoke("call_listen", { mic: mic || null, heard }).catch(reject);
  });

/** Resolves when the speech ends or something else takes its place. */
const readAloud = (text: string, voice: string, onStart: () => void) =>
  new Promise<void>((resolve, reject) => {
    const progress = new Channel<"started" | "ended">((step) => (step === "started" ? onStart() : resolve()));
    invoke("call_speak", { text, voice: voice || null, progress }).catch(reject);
  });

const quiet = () => void invoke("call_quiet").catch(() => {});

/**
 * A voice call with a familiar on this Mac. What's said stays out of the chat, and its replies are read
 * aloud (see `calls.rs`). `onEnded` gets what went wrong, and any words that never reached the familiar.
 */
export function createCall(chat: {
  agent: () => Agent;
  busy: () => boolean;
  messages: () => Message[];
  onSent: (message: Message) => void;
  onEnded: (problem: string, unsent?: string) => void;
}) {
  const [on, setOn] = createSignal(false);
  const [phase, setPhase] = createSignal<AudioPhase>("idle");
  const [muted, setMuted] = createSignal(false);
  const [sound, setSound] = createSignal<Sound>({ mics: [], voices: [] });
  const [mic, setMic] = createSignal(localStorage.getItem(MIC_KEY) ?? "");
  const [voice, setVoice] = createSignal("");
  const [prompt, setPrompt] = createSignal<number | null>(null);
  /** Who the call is with, or "" without one. */
  let agentId = "";
  /** What was last said, until its reply can be heard. */
  let unheard: number | null = null;
  let spoken = 0;
  let started = false;
  let reading = false;
  let version = 0;

  const tell = (to: string, messageId: number | null, heard: boolean) => {
    if (messageId === null) return;
    if (unheard === messageId) unheard = null;
    void invoke("call_heard", { agentId: to, messageId, heard }).catch(() => {});
  };

  const dropReply = () => {
    tell(agentId, unheard, false);
    spoken = 0;
    started = false;
    reading = false;
    setPrompt(null);
  };

  const end = (problem = "", unsent?: string) => {
    if (!agentId) return;
    version++;
    dropReply();
    agentId = "";
    quiet();
    setOn(false);
    setPhase("idle");
    setMuted(false);
    if (problem) chat.onEnded(problem, unsent);
  };

  const say = async (words: string) => {
    const id = ++version;
    const to = agentId;
    dropReply();
    setPhase("waiting");
    try {
      const sent = await invoke<Message>("send_call", { agentId: to, text: words });
      // The call ended while this was on its way.
      if (id !== version) return tell(to, sent.id, false);
      unheard = sent.id;
      chat.onSent(sent);
      setPrompt(sent.id);
    } catch (e) {
      if (id === version) end(errorText(e), words);
    }
  };

  const listen = async (since = Date.now()) => {
    const id = ++version;
    setPhase("listening");
    try {
      const words = await listenOnce(mic());
      if (id !== version) return;
      if (words === null) return end();
      if (words) return void say(words);
      // Muted while it settled.
      if (muted()) return setPhase("idle");
      if (Date.now() - since < SILENCE_MS) return void listen(since);
      end("The call ended after two minutes of silence.");
    } catch (e) {
      if (id === version) end(errorText(e));
    }
  };

  const reply = createMemo(() => (prompt() === null || agentId !== chat.agent().id ? undefined : voiceAnswer(chat.messages(), prompt()!, chat.busy())));

  const speakChunk = async (words: string) => {
    const id = ++version;
    reading = true;
    setPhase("speaking");
    try {
      await readAloud(words, voice(), () => {
        if (id !== version) return;
        started = true;
        if (reply()?.over) tell(agentId, unheard, true);
      });
      if (id !== version) return;
      reading = false;
      setPhase("waiting");
      advance(reply());
    } catch (e) {
      if (id === version) end(errorText(e));
    }
  };

  const speakSample = async (words: string) => {
    const id = ++version;
    setPhase("speaking");
    try {
      await readAloud(words, voice(), () => {});
      if (id !== version) return;
      if (muted()) setPhase("idle");
      else void listen();
    } catch (e) {
      if (id === version) end(errorText(e));
    }
  };

  const advance = (answer = reply()) => {
    if (answer === undefined) return;
    if (!answer) return end("The call ended before the reply could be read aloud.");
    if (answer.over && started) tell(agentId, unheard, true);
    if (reading) return;
    const next = answer.text.slice(spoken).trim();
    if (next) {
      spoken = answer.text.length;
      void speakChunk(next);
      return;
    }
    if (!answer.over) return;
    dropReply();
    if (muted()) setPhase("idle");
    else void listen();
  };

  const pause = () => {
    version++;
    dropReply();
    quiet();
    setPhase("idle");
  };

  const loadSound = () => void invoke<Sound>("call_sound").then(setSound, () => {});

  createEffect(reply, (answer) => advance(answer));

  createEffect(createMemo(() => (phase() === "speaking" ? null : voiceProgress(chat.messages(), prompt()))), (progress) => {
    if (progress === null) return;
    const timer = setTimeout(() => end("The call ended after two minutes without an update. The reply will show up here."), SILENCE_MS);
    return () => clearTimeout(timer);
  });

  // Closing the window to the background hangs up.
  const closed = onEvent("call_ended", () => end());
  onCleanup(() => {
    end();
    void closed.then((stop) => stop());
  });

  return {
    on,
    phase,
    muted,
    sound,
    mic,
    voice,
    end,
    loadSound,
    start: () => {
      const agent = chat.agent();
      agentId = agent.id;
      setVoice(localStorage.getItem(voiceKey(agentId)) ?? "");
      setOn(true);
      if (!agent.home) void invoke("call_start", { agentId }).catch(() => {});
      loadSound();
      flush();
      void listen();
    },
    /** Interrupts the reply, or sends what's been said so far. */
    track: () => {
      if (phase() === "speaking") {
        dropReply();
        return muted() ? pause() : void listen();
      }
      setPhase("finishing");
      void invoke("call_send_now").catch(() => {});
    },
    mute: () => {
      const off = !muted();
      setMuted(off);
      if (off && phase() === "listening") pause();
      else if (!off && phase() === "idle") void listen();
    },
    pickMic: (id: string) => {
      localStorage.setItem(MIC_KEY, id);
      setMic(id);
      flush();
      if (phase() === "listening") void listen();
    },
    pickVoice: (id: string) => {
      localStorage.setItem(voiceKey(agentId), id);
      setVoice(id);
      flush();
      // Names say little about how a voice sounds.
      if (phase() === "listening" || phase() === "idle") {
        dropReply();
        void speakSample(`Hi, it’s ${chat.agent().name}. This is how I sound.`);
      }
    },
  };
}
