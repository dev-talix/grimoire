import { getCurrentWindow } from "@tauri-apps/api/window";
import { Menu } from "@tauri-apps/api/menu";
import { createMemo, createSignal, createStore, flush, For, onCleanup, onSettled, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import Chat from "./Chat";
import { createChatStore } from "./chatStore";
import { api, onEvent, onMountAsync, subscribe, type Agent } from "./api";
import { inkFor } from "./avatar";
import { avatarPicture } from "./avatarPicture";
import { isRemote } from "./linked";
import { createMoods } from "./moods";
import { runningModelName } from "./models";
import { arrange, move } from "./dockOrder";
import "./dock.css";

type Phase = "closed" | "opening" | "open" | "closing";
/** A familiar being dragged, and whether the pointer is off the rail, where letting go removes it. */
type Drag = { id: string; away: boolean };

const PAD = 10;
const RAIL = 56;
const SLOT = 46;
const PANEL_WIDTH = 384;
const PANEL_HEIGHT = 600;
const GAP = 8;
/** Room beside the closed rail for a familiar's name, there only while the pointer is on the rail: the window blocks clicks even where it's clear. */
const LABEL_WIDTH = 208;
/** The strip left at the screen edge while the rail is tucked away. It has to reach the edge, or the pointer can't find it. */
const STRIP = 3;
/** How far past the rail a drag can go before letting go takes the familiar out of the dock. */
const SLACK = 16;
const DRAG_START = 4;
const STOW_MS = 260;
const CLOSE_MS = 190;
const BLUR_GRACE_MS = 200;

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

export default function Dock() {
  const [all, setAgents] = createSignal<Agent[]>([]);
  const [hidden, setHidden] = createSignal<string[]>([]);
  const [order, setOrder] = createSignal<string[]>([]);
  const [autoHide, setAutoHide] = createSignal(false);
  // The familiars you chose to keep in the dock, in the order you put them. Linked Macs' familiars stay out.
  const agents = createMemo(() => arrange(all().filter((a) => !isRemote(a) && !hidden().includes(a.id)), order()));
  const [busy, setBusy] = createStore<Record<string, boolean>>({});
  const [unread, setUnread] = createStore<Record<string, boolean>>({});
  const [edge, setEdge] = createSignal<"left" | "right">("right");
  const [phase, setPhase] = createSignal<Phase>("closed");
  const [selected, setSelected] = createSignal<string | null>(null);
  const [entered, setEntered] = createSignal(false);
  const [pointing, setPointing] = createSignal(false);
  // Whether the pointer is over the window at all, and whether a menu is up. Either keeps an auto-hidden rail in view.
  const [inside, setInside] = createSignal(false);
  const [menuOpen, setMenuOpen] = createSignal(false);
  const [drag, setDrag] = createSignal<Drag | null>(null);
  // The familiar whose name shows, and the height its button is at.
  const [named, setNamed] = createSignal<{ id: string; y: number } | null>(null, { equals: (a, b) => a?.id === b?.id && a?.y === b?.y });
  const chat = createChatStore(selected);
  const moods = createMoods();
  let rail: HTMLElement | undefined;
  let blurTimer: number | undefined;
  let stowTimer: number | undefined;
  // Set when the next click only ends a drag or a Control-click.
  let skipClick = false;
  const current = () => agents().find((a) => a.id === selected());
  const panelVisible = () => phase() !== "closed";
  const shown = () => !autoHide() || inside() || menuOpen() || drag() !== null || panelVisible();

  const railHeight = createMemo(() => PAD + agents().length * SLOT + PAD - 6);
  const closedSize = () => ({ width: RAIL + PAD * 2 + (pointing() ? LABEL_WIDTH : 0), height: railHeight() + PAD * 2 });
  const openSize = () => ({ width: RAIL + GAP + PANEL_WIDTH + PAD * 2, height: Math.max(PANEL_HEIGHT, railHeight()) + PAD * 2 });
  const stripSize = () => ({ width: STRIP, height: railHeight() + PAD * 2 });

  let busyResizing: Promise<void> = Promise.resolve();
  const resize = (size: { width: number; height: number }, focus: boolean) => {
    // With no familiars to show, the dock steps off the screen until one comes back.
    const empty = agents().length === 0;
    // Auto-hidden, the window sits flush with the edge, so the pointer that reveals the rail stays inside it.
    busyResizing = busyResizing.then(() => (empty ? api.dockHide() : api.dockResize(size.width, size.height, focus, autoHide())).catch(() => undefined));
    return busyResizing;
  };

  /** Sizes the window for what shows now. A rail that tucks away waits a moment, so it can slide out before the window shrinks. */
  const fit = () => {
    clearTimeout(stowTimer);
    flush(); // The state it reads was often set a line earlier.
    if (shown()) return void resize(panelVisible() ? openSize() : closedSize(), false);
    stowTimer = window.setTimeout(() => {
      if (!shown()) void resize(stripSize(), false);
    }, reducedMotion() ? 0 : STOW_MS);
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
    setPhase("closed");
    setSelected(null);
    fit();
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
    const changed = inside() !== !!at || pointing() !== onRail;
    setInside(!!at);
    setPointing(onRail);
    if (!changed) return;
    if (!panelVisible()) fit();
  };

  /** Applies a new list of familiars or of hidden ones, closing the chat if its familiar left. */
  const settle = () => {
    flush(); // agents() below reads the new list.
    if (selected() && !agents().some((a) => a.id === selected())) void close();
    if (!panelVisible()) fit();
  };

  const refreshAgents = async () => {
    setAgents(await api.listAgents().catch(() => [] as Agent[]));
    settle();
  };

  /** Whether the pointer is past the rail by more than a drag may stray. */
  const awayFromRail = (x: number, y: number) => {
    const box = rail?.getBoundingClientRect();
    if (!box) return false;
    return x < box.left - SLACK || x > box.right + SLACK || y < box.top - SLACK || y > box.bottom + SLACK;
  };

  const saveOrder = (ids: string[]) => {
    setOrder(ids);
    void api.setDockOrder(ids).catch(() => undefined);
  };

  /** Puts a familiar's picture under the pointer. It's a window of its own, so it can leave the dock's. */
  const carry = async (button: HTMLElement, press: PointerEvent, held: () => boolean) => {
    const avatar = button.querySelector("svg");
    if (!avatar) return;
    const { left, top } = avatar.getBoundingClientRect();
    const picture = await avatarPicture(avatar);
    if (held()) await api.dockCarry(picture, avatar.width.baseVal.value, press.clientX - left, press.clientY - top);
  };

  /** Drags a familiar along the rail. Listens on the window, since the pointer can leave the dock while it's held. */
  const onGrab = (agent: Agent, press: PointerEvent) => {
    if (press.button !== 0 || press.ctrlKey) return;
    skipClick = false;
    const button = press.currentTarget as HTMLElement;
    const from = agents().findIndex((a) => a.id === agent.id);
    let moved = false;
    let held = true;
    const onMove = (e: PointerEvent) => {
      const dy = e.clientY - press.clientY;
      if (!moved) {
        if (Math.abs(dy) + Math.abs(e.clientX - press.clientX) < DRAG_START) return;
        moved = true;
        void carry(button, press, () => held).catch(() => undefined);
      }
      const here = agents().findIndex((a) => a.id === agent.id);
      if (here < 0) return; // Deleted or hidden while it was held.
      const to = Math.min(agents().length - 1, Math.max(0, from + Math.round(dy / SLOT)));
      if (to !== here) setOrder(move(agents().map((a) => a.id), here, to));
      setDrag({ id: agent.id, away: awayFromRail(e.clientX, e.clientY) });
    };
    const finish = (removing: boolean) => {
      held = false;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      setDrag(null);
      if (!moved) return;
      skipClick = true;
      setNamed(null); // The pointer isn't followed during a drag, so this is from before it.
      const ids = agents().map((a) => a.id);
      if (removing) {
        const before = hidden();
        setInside(false);
        setPointing(false);
        setHidden([...before, agent.id]);
        saveOrder(ids.filter((id) => id !== agent.id));
        void api.setDockHidden([...before, agent.id]).catch(() => {
          setHidden(before);
          settle();
        });
      } else {
        saveOrder(ids);
      }
      fit();
    };
    const onUp = (e: PointerEvent) => finish(awayFromRail(e.clientX, e.clientY));
    const onCancel = () => finish(false);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  };

  const toggleAutoHide = () => {
    const next = !autoHide();
    setAutoHide(next);
    void api.setDockAutoHide(next).catch(() => undefined);
    fit();
  };

  /** Pops up a native menu, since the dock's window is too small to hold one. The dock stays up while it's open. */
  const showMenu = async (id: string | undefined) => {
    setMenuOpen(true);
    try {
      const menu = await Menu.new({
        items: [
          ...(id ? [{ text: "Edit", action: () => void openInGrimoire(id) }, { item: "Separator" as const }] : []),
          { text: "Hide Automatically", checked: autoHide(), action: toggleAutoHide },
        ],
      });
      await menu.popup().finally(() => menu.close());
    } finally {
      setMenuOpen(false);
      fit();
    }
  };

  const onContextMenu = (e: MouseEvent) => {
    e.preventDefault();
    const button = e.target instanceof Element ? e.target.closest(".dock-agent") : null;
    const id = button?.getAttribute("data-id") ?? undefined;
    const show = () => void setTimeout(() => void showMenu(id).catch(() => undefined), 0);
    if (e.ctrlKey) skipClick = true;
    // VoiceOver asks for the menu without a press.
    if (!e.buttons) return show();
    // WebKit fires this on press. A menu opened then swallows the release and stalls the page's drags.
    window.addEventListener("mouseup", show, { once: true });
  };

  onMountAsync(async (keep) => {
    const initial = await api.dockEdge().catch(() => null);
    if (initial) setEdge(initial);
    const [list, running, left, saved, tucked] = await Promise.all([
      api.listAgents(),
      api.busyAgents(),
      api.dockHidden().catch(() => [] as string[]),
      api.dockOrder().catch(() => [] as string[]),
      api.dockAutoHide().catch(() => false),
    ]);
    setAgents(list);
    setHidden(left);
    setOrder(saved);
    setAutoHide(tucked);
    setBusy((b) => {
      for (const id of running) b[id] = true;
    });
    fit();
    await busyResizing;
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
        fit();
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

  onCleanup(() => {
    clearTimeout(blurTimer);
    clearTimeout(stowTimer);
  });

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
    <div data-edge={edge()} data-phase={phase()} class={["dock", { entered: entered(), stowed: !shown() }]}>
      <nav
        class="dock-rail"
        data-slot="dock"
        aria-label="Familiars"
        style={{ height: `${railHeight()}px` }}
        ref={rail}
        onContextMenu={onContextMenu}
      >
        <For each={agents()}>
          {(agent, index) => {
            const dragging = () => drag()?.id === agent.id;
            return (
              <button
                class={["dock-agent", { active: selected() === agent.id && panelVisible(), named: named()?.id === agent.id, dragging: dragging(), away: dragging() && !!drag()?.away }]}
                data-id={agent.id}
                style={{ "--agent": agent.avatar.color, "--stagger": `${index() * 35}ms` }}
                aria-label={`${agent.name}, ${status(agent)}`}
                aria-pressed={selected() === agent.id && panelVisible() ? "true" : "false"}
                onClick={(e) => {
                  // The keyboard and VoiceOver click with no press before them, so there's no drag to skip.
                  if (!skipClick || !e.detail) void open(agent.id);
                  skipClick = false;
                }}
                onPointerDown={(e) => onGrab(agent, e)}
              >
                <BotAvatar avatar={agent.avatar} size={36} mood={moods.mood(agent.id, !!busy[agent.id])} fluid />
                <Show when={!busy[agent.id] && unread[agent.id]}>
                  <span class="dock-dot" aria-hidden="true" />
                </Show>
              </button>
            );
          }}
        </For>
      </nav>

      <Show when={!drag() && agents().find((a) => a.id === named()?.id)}>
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
