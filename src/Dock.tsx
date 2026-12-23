import { getCurrentWindow } from "@tauri-apps/api/window";
import { createMemo, createSignal, createStore, flush, For, onCleanup, onSettled, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import Chat from "./Chat";
import { createChatStore } from "./chatStore";
import { api, onEvent, onMountAsync, subscribe, type Agent } from "./api";
import { inkFor } from "./avatar";
import { isRemote } from "./linked";
import { createMoods } from "./moods";
import { runningModelName } from "./models";
import "./dock.css";

type Phase = "closed" | "opening" | "open" | "closing";

const PAD = 10;
const RAIL = 56;
const SLOT = 46;
const PANEL_WIDTH = 384;
const PANEL_HEIGHT = 600;
const GAP = 8;
/** Room beside the closed rail for a familiar's name, there only while the pointer is on the rail: the window blocks clicks even where it's clear. */
const LABEL_WIDTH = 208;
const CLOSE_MS = 190;
const BLUR_GRACE_MS = 200;

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

export default function Dock() {
  const [all, setAgents] = createSignal<Agent[]>([]);
  const [hidden, setHidden] = createSignal<string[]>([]);
  // The familiars you chose to keep in the dock, in sidebar order. Linked Macs' familiars stay out.
  const agents = createMemo(() => all().filter((a) => !isRemote(a) && !hidden().includes(a.id)));
  const [busy, setBusy] = createStore<Record<string, boolean>>({});
  const [unread, setUnread] = createStore<Record<string, boolean>>({});
  const [edge, setEdge] = createSignal<"left" | "right">("right");
  const [phase, setPhase] = createSignal<Phase>("closed");
  const [selected, setSelected] = createSignal<string | null>(null);
  const [entered, setEntered] = createSignal(false);
  const [pointing, setPointing] = createSignal(false);
  // The familiar whose name shows, and the height its button is at.
  const [named, setNamed] = createSignal<{ id: string; y: number } | null>(null, { equals: (a, b) => a?.id === b?.id && a?.y === b?.y });
  const chat = createChatStore(selected);
  const moods = createMoods();
  let blurTimer: number | undefined;
  const current = () => agents().find((a) => a.id === selected());
  const panelVisible = () => phase() !== "closed";

  const railHeight = createMemo(() => PAD + agents().length * SLOT + PAD - 6);
  const closedSize = () => ({ width: RAIL + PAD * 2 + (pointing() ? LABEL_WIDTH : 0), height: railHeight() + PAD * 2 });
  const openSize = () => ({ width: RAIL + GAP + PANEL_WIDTH + PAD * 2, height: Math.max(PANEL_HEIGHT, railHeight()) + PAD * 2 });

  let busyResizing: Promise<void> = Promise.resolve();
  const resize = (size: { width: number; height: number }, focus: boolean) => {
    // With no familiars to show, the dock steps off the screen until one comes back.
    const empty = agents().length === 0;
    busyResizing = busyResizing.then(() => (empty ? api.dockHide() : api.dockResize(size.width, size.height, focus)).catch(() => undefined));
    return busyResizing;
  };

  const open = async (id: string) => {
    setUnread((u) => {
      u[id] = false;
    });
    if (phase() === "open" || phase() === "opening") {
      if (selected() === id) return close();
      setSelected(id);
      return;
    }
    setSelected(id);
    setPhase("opening");
    await resize(openSize(), true);
    await nextFrame();
    setPhase("open");
  };

  const close = async () => {
    if (phase() === "closed" || phase() === "closing") return;
    setPhase("closing");
    await new Promise((resolve) => setTimeout(resolve, reducedMotion() ? 0 : CLOSE_MS));
    if (phase() !== "closing") return;
    await resize(closedSize(), false);
    setPhase("closed");
    setSelected(null);
  };

  const openInGrimoire = async (id: string) => {
    await api.showMain(id).catch(() => undefined);
    void close();
  };

  const showName = (button?: Element | null) => {
    const id = button?.getAttribute("data-id");
    if (!button || !id) return setNamed(null);
    const { top, height } = button.getBoundingClientRect();
    setNamed({ id, y: top + height / 2 });
  };

  /** Follows the pointer from Rust: the page gets no hover events of its own while another app is in front. */
  const onPointer = (at: { left: number; right: number; bottom: number } | null) => {
    const x = at && (edge() === "left" ? at.left : window.innerWidth - at.right);
    const over = at && x !== null ? document.elementFromPoint(x, window.innerHeight - at.bottom) : null;
    const onRail = !!over?.closest(".dock-rail");
    const button = over?.closest(".dock-agent");
    // Between two buttons the last name stays, so moving along the rail doesn't blink.
    if (button || !onRail) showName(button);
    if (onRail === pointing()) return;
    setPointing(onRail);
    flush(); // closedSize() reads it.
    if (phase() === "closed") void resize(closedSize(), false);
  };

  /** Applies a new list of familiars or of hidden ones, closing the chat if its familiar left. */
  const settle = () => {
    flush(); // closedSize() below reads the new agent count.
    if (selected() && !agents().some((a) => a.id === selected())) void close();
    if (phase() === "closed") void resize(closedSize(), false);
  };

  const refreshAgents = async () => {
    setAgents(await api.listAgents().catch(() => [] as Agent[]));
    settle();
  };

  onMountAsync(async (keep) => {
    const initial = await api.dockEdge().catch(() => null);
    if (initial) setEdge(initial);
    const [list, running, left] = await Promise.all([api.listAgents(), api.busyAgents(), api.dockHidden().catch(() => [] as string[])]);
    setAgents(list);
    setHidden(left);
    setBusy((b) => {
      for (const id of running) b[id] = true;
    });
    flush(); // closedSize() reads the agent count.
    await resize(closedSize(), false);
    await nextFrame();
    setEntered(true);

    const stops = await Promise.all([
      subscribe({
        message: (message) => {
          chat.onMessage(message);
          moods.onMessage(message);
        },
        delta: chat.onDelta,
        status: ({ agentId, busy: running }) => {
          setBusy((b) => {
            b[agentId] = running;
          });
          moods.onStatus(agentId, running);
          if (!running && agentId !== selected()) {
            setUnread((u) => {
              u[agentId] = true;
            });
          }
        },
      }),
      onEvent<null>("agents_changed", refreshAgents),
      onEvent<string[]>("dock_hidden", (next) => {
        setHidden(next);
        settle();
      }),
      onEvent<{ agentId: string; model: string }>("agent_model", ({ agentId, model }) =>
        setAgents((list) => list.map((a) => (a.id === agentId ? { ...a, activeModel: model } : a))),
      ),
      onEvent("dock_pointer", onPointer),
      onEvent<"left" | "right">("dock_edge", (next) => {
        setEdge(next);
        void resize(panelVisible() ? openSize() : closedSize(), false);
      }),
      getCurrentWindow().onFocusChanged(({ payload: focused }) => {
        clearTimeout(blurTimer);
        if (focused) return;
        if (!pointing()) showName();
        blurTimer = window.setTimeout(async () => {
          const stillAway = !document.hasFocus() && !(await getCurrentWindow().isFocused().catch(() => false));
          if (stillAway) void close();
        }, BLUR_GRACE_MS);
      }),
    ]);
    stops.forEach(keep);
  });

  onCleanup(() => clearTimeout(blurTimer));

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && panelVisible()) {
      e.preventDefault();
      void close();
    }
  };
  // Tab moves the name along with the keyboard. Not on focus, which the first button gets whenever the window opens.
  const onTabbed = (e: KeyboardEvent) => e.key === "Tab" && showName(document.activeElement?.closest(".dock-agent"));
  onSettled(() => {
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onTabbed);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onTabbed);
    };
  });

  const status = (agent: Agent) => (busy[agent.id] ? "Working" : unread[agent.id] ? "New reply" : runningModelName(agent));

  return (
    <div data-edge={edge()} data-phase={phase()} class={["dock", { entered: entered() }]}>
      <nav class="dock-rail" data-slot="dock" aria-label="Familiars" style={{ height: `${railHeight()}px` }}>
        <For each={agents()}>
          {(agent, index) => (
            <button
              class={["dock-agent", { active: selected() === agent.id && panelVisible(), named: named()?.id === agent.id }]}
              data-id={agent.id}
              style={{ "--agent": agent.avatar.color, "--stagger": `${index() * 35}ms` }}
              aria-label={`${agent.name}, ${status(agent)}`}
              aria-pressed={selected() === agent.id && panelVisible() ? "true" : "false"}
              onClick={() => void open(agent.id)}
            >
              <BotAvatar avatar={agent.avatar} size={36} mood={moods.mood(agent.id, !!busy[agent.id])} fluid />
              <Show when={!busy[agent.id] && unread[agent.id]}>
                <span class="dock-dot" aria-hidden="true" />
              </Show>
            </button>
          )}
        </For>
      </nav>

      <Show when={agents().find((a) => a.id === named()?.id)}>
        {(agent) => (
          <div class="dock-label" aria-hidden="true" style={{ top: `${named()?.y ?? 0}px` }}>
            <span>{agent().name}</span>
            <Show when={busy[agent().id] || unread[agent().id]}>
              <small>{status(agent())}</small>
            </Show>
          </div>
        )}
      </Show>

      <Show when={panelVisible() && current()}>
        {(agent) => (
          <div
            class="dock-panel"
            style={{ "--agent": agent().avatar.color, "--agent-ink": inkFor(agent().avatar.color) }}
          >
            <Chat
              agent={agent()}
              busy={!!busy[agent().id]}
              mood={moods.mood(agent().id, !!busy[agent().id])}
              store={chat}
              onEdit={() => void openInGrimoire(agent().id)}
              onAgentUpdated={(updated) => setAgents((list) => list.map((a) => (a.id === updated.id ? updated : a)))}
              compact={{ onClose: () => void close(), onOpenMain: () => void openInGrimoire(agent().id) }}
            />
          </div>
        )}
      </Show>
    </div>
  );
}
