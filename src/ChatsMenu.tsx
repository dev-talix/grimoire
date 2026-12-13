import { createMemo, createSignal, flush, For, onCleanup, onSettled, Show } from "solid-js";
import { relativeTime, type ChatInfo } from "./api";
import { CheckIcon, ComposeIcon, EditIcon, SearchIcon, TrashIcon } from "./icons";
import "./chats.css";

export const chatTitle = (chat: ChatInfo | undefined) => chat?.title || "New chat";

/** The chat header's list of a familiar's chats: filter, open, rename, delete, or start a new one. */
export default function ChatsMenu(props: {
  chats: ChatInfo[];
  busy: boolean;
  onOpen: (chat: ChatInfo) => void;
  onNew: () => void;
  onRename: (chat: ChatInfo, title: string) => Promise<boolean>;
  onDelete: (chat: ChatInfo) => Promise<boolean>;
  onClose: () => void;
}) {
  const [filter, setFilter] = createSignal("");
  const [renaming, setRenaming] = createSignal<string | null>(null);
  const [confirming, setConfirming] = createSignal<string | null>(null);
  let panel!: HTMLDivElement;
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  // Every word typed must appear in the title; the list keeps its most-recent-first order.
  const shown = createMemo(() => {
    const words = filter().toLowerCase().split(/\s+/).filter(Boolean);
    return props.chats.filter((chat) => words.every((word) => chatTitle(chat).toLowerCase().includes(word)));
  });

  // Arrow keys move between the filter box and enabled rows; Escape closes only while focus is inside the menu.
  const stops = () => Array.from(panel.querySelectorAll<HTMLElement>("[data-nav]:not(:disabled)"));
  const isInside = (node: Node | null) =>
    !!node && (panel.contains(node) || !!(node as Element).closest?.("[data-chats-trigger]"));
  const onFocusIn = (e: FocusEvent) => {
    if (!isInside(e.target as Node | null)) props.onClose();
  };
  const closeAndRestore = () => {
    const trigger = document.querySelector<HTMLElement>("[data-chats-trigger]");
    props.onClose();
    queueMicrotask(() => trigger?.focus());
  };
  const restoreRowFocus = (chatId: string | null) => {
    flush();
    const row = chatId ? panel.querySelector<HTMLElement>(`[data-chat-id="${CSS.escape(chatId)}"]`) : null;
    (row && !row.hasAttribute("disabled") ? row : panel.querySelector<HTMLInputElement>("input"))?.focus();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const active = document.activeElement;
    if (!isInside(active)) {
      if (e.key === "Escape" || e.key === "Tab") props.onClose();
      return;
    }
    if (e.key === "Escape") {
      e.stopPropagation();
      e.preventDefault();
      const wasRenaming = renaming();
      if (wasRenaming) {
        setRenaming(null);
        restoreRowFocus(wasRenaming);
      } else {
        closeAndRestore();
      }
      return;
    }
    if ((e.key !== "ArrowDown" && e.key !== "ArrowUp") || renaming()) return;
    const list = stops();
    if (!list.length) return;
    const activeEl = active instanceof HTMLElement ? active : null;
    const anchor = activeEl?.closest(".chats-row")?.querySelector<HTMLElement>("[data-nav]") ?? activeEl;
    const at = anchor ? list.indexOf(anchor) : -1;
    let next: number;
    if (at !== -1) {
      next = e.key === "ArrowDown" ? Math.min(at + 1, list.length - 1) : Math.max(at - 1, 0);
    } else if (anchor && panel.contains(anchor)) {
      const isAfter = (el: HTMLElement) => !!(anchor.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING);
      if (e.key === "ArrowDown") {
        const idx = list.findIndex(isAfter);
        next = idx === -1 ? list.length - 1 : idx;
      } else {
        let idx = -1;
        for (let i = list.length - 1; i >= 0; i--) {
          if (!isAfter(list[i]) && list[i] !== anchor) {
            idx = i;
            break;
          }
        }
        next = idx === -1 ? 0 : idx;
      }
    } else {
      next = e.key === "ArrowDown" ? 0 : list.length - 1;
    }
    e.preventDefault();
    list[next]?.focus();
  };
  const onPointer = (e: PointerEvent) => {
    if (!isInside(e.target as Node | null)) props.onClose();
  };
  onSettled(() => {
    const listenTimer = setTimeout(() => {
      document.addEventListener("pointerdown", onPointer);
      document.addEventListener("focusin", onFocusIn, true);
    });
    document.addEventListener("keydown", onKey, true);
    panel.querySelector<HTMLInputElement>("input")?.focus();
    return () => {
      clearTimeout(listenTimer);
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("focusin", onFocusIn, true);
    };
  });

  const askDelete = (chat: ChatInfo) => {
    if (confirming() === chat.id) {
      clearTimeout(confirmTimer);
      setConfirming(null);
      const list = shown();
      const idx = list.findIndex((c) => c.id === chat.id);
      const candidates = [...list.slice(idx + 1), ...list.slice(0, idx).reverse()];
      const neighbor = candidates.find((c) => !props.busy || c.current)?.id ?? null;
      void props.onDelete(chat).then((ok) => {
        restoreRowFocus(ok ? neighbor : chat.id);
      });
      return;
    }
    setConfirming(chat.id);
    clearTimeout(confirmTimer);
    confirmTimer = window.setTimeout(() => setConfirming(null), 4000);
  };

  return (
    <div class="picker chats-menu" ref={panel} role="dialog" aria-label="Chats">
      <label class="chats-filter">
        <SearchIcon />
        <input
          data-nav
          placeholder="Filter chats"
          aria-label="Filter chats"
          value={filter()}
          onInput={(e) => setFilter(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing) {
              const first = shown().find((chat) => !props.busy || chat.current);
              if (first) props.onOpen(first);
            }
          }}
        />
      </label>
      <button type="button" class="picker-item chats-new" data-nav disabled={props.busy} title={props.busy ? "Wait for the reply to finish" : undefined} onClick={props.onNew}>
        <ComposeIcon />
        <span class="picker-name">New chat</span>
      </button>
      <div class="picker-section">Chats</div>
      <div class="picker-list" role="list">
        <Show when={shown().length} fallback={<div class="picker-status">No chats match.</div>}>
          <For each={shown()}>
            {(chat) => (
              <div class={["chats-row", { current: chat.current }]} role="listitem">
                <Show
                  when={renaming() === chat.id}
                  fallback={
                    <>
                      <button
                        type="button"
                        class="picker-item"
                        data-nav
                        data-chat-id={chat.id}
                        aria-current={chat.current ? "true" : undefined}
                        disabled={props.busy && !chat.current}
                        onClick={() => props.onOpen(chat)}
                      >
                        <span class="picker-text">
                          <span class="picker-name">{chatTitle(chat)}</span>
                          <span class="picker-note">{relativeTime(chat.updatedAt)}</span>
                        </span>
                        <Show when={chat.current}>
                          <CheckIcon />
                        </Show>
                      </button>
                      <span class="chats-actions">
                        <button type="button" class="mini-button" aria-label={`Rename ${chatTitle(chat)}`} title="Rename" onClick={() => setRenaming(chat.id)}>
                          <EditIcon />
                        </button>
                        <button
                          type="button"
                          class={["mini-button", { "chats-confirm": confirming() === chat.id }]}
                          aria-label={confirming() === chat.id ? "Click again to delete" : `Delete ${chatTitle(chat)}`}
                          title={confirming() === chat.id ? "Click again to delete" : "Delete"}
                          disabled={props.busy && chat.current}
                          onClick={() => askDelete(chat)}
                        >
                          <TrashIcon />
                          <Show when={confirming() === chat.id}>
                            <span>Delete?</span>
                          </Show>
                        </button>
                      </span>
                    </>
                  }
                >
                  <input
                    class="chats-rename"
                    aria-label="Chat title"
                    value={chat.title}
                    maxlength={80}
                    ref={(el) =>
                      queueMicrotask(() => {
                        el.focus();
                        el.select();
                      })
                    }
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.isComposing) {
                        const title = e.currentTarget.value;
                        void props.onRename(chat, title).then((ok) => {
                          if (!ok) return;
                          setRenaming(null);
                          restoreRowFocus(chat.id);
                        });
                      }
                    }}
                    onBlur={() => setRenaming(null)}
                  />
                </Show>
              </div>
            )}
          </For>
        </Show>
      </div>
    </div>
  );
}
