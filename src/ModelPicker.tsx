import { createEffect, createSignal, For, onSettled, Show } from "solid-js";
import { createFetch, isCli, isCloud, isTextOnly, PROVIDER_NAMES, type Agent, type ModelOption } from "./api";
import { CheckIcon } from "./icons";
import { rovingRadioKey } from "./ui";
import { effortName, modelCatalog, modelListHint, modelName } from "./models";

export default function ModelPicker(props: {
  agent: Agent;
  trigger?: () => HTMLElement | undefined;
  onPick: (model: string, effort: string) => void;
  onClose: () => void;
}) {
  const local = () => isTextOnly(props.agent.provider);
  // These list too many models to scroll through.
  const searchable = () => isCloud(props.agent.provider) || props.agent.provider === "opencode-agent";
  const [query, setQuery] = createSignal("");
  const catalog = createFetch(() => props.agent.provider, modelCatalog);
  let panel!: HTMLDivElement;
  let listEl!: HTMLDivElement;

  const models = () => catalog() ?? [];
  const shown = () => models().filter((m) => `${m.name} ${m.id}`.toLowerCase().includes(query().trim().toLowerCase()));
  const selected = () => props.agent.model ?? "";
  const effort = () => props.agent.effort ?? "";
  const modelIds = () => (local() ? models().map((m) => m.id) : ["", ...models().map((m) => m.id)]);
  const hasSelectedModel = () => modelIds().includes(selected());
  const current = (): ModelOption | undefined =>
    models().find((m) => m.id === selected()) ?? (selected() ? undefined : models().find((m) => m.isDefault));
  const efforts = () => current()?.efforts ?? (isCli(props.agent.provider) ? ["low", "medium", "high", "xhigh", "max"] : []);
  const defaultNote = () => {
    const active = props.agent.activeModel;
    if (active && !selected()) return `Now ${modelName(active, models())}`;
    const fallback = models().find((m) => m.isDefault);
    return fallback ? `Now ${fallback.name}` : `Your ${PROVIDER_NAMES[props.agent.provider]} setting`;
  };

  const pickModel = (id: string) => {
    const next = models().find((m) => m.id === id);
    const keepEffort = !effort() || !next || next.efforts.includes(effort());
    props.onPick(id, keepEffort ? effort() : "");
  };

  let opener: HTMLElement | null = null;
  let initialFocusEl: HTMLElement | null = null;
  let effortEl: HTMLDivElement | undefined;
  let userMovedFocus = false;

  const focusSelectedModel = () => {
    if (!listEl) return;
    const target =
      listEl.querySelector<HTMLButtonElement>('[role="menuitemradio"][aria-checked="true"]') ??
      listEl.querySelector<HTMLButtonElement>('[role="menuitemradio"]');
    if (target) {
      target.focus({ preventScroll: true });
      const listRect = listEl.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      if (targetRect.top < listRect.top) {
        listEl.scrollTop -= listRect.top - targetRect.top;
      } else if (targetRect.bottom > listRect.bottom) {
        listEl.scrollTop += targetRect.bottom - listRect.bottom;
      }
    }
    initialFocusEl = target;
  };

  const closeAndRestore = () => {
    const back = props.trigger?.() ?? opener;
    props.onClose();
    queueMicrotask(() => back?.focus());
  };

  const onModelKey = (e: KeyboardEvent, idx: number) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const items = Array.from(listEl.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]:not(:disabled)'));
    if (!items.length) return;
    let next = -1;
    if (e.key === "ArrowDown") next = (idx + 1) % items.length;
    else if (e.key === "ArrowUp") next = (idx - 1 + items.length) % items.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = items.length - 1;
    else return;
    e.preventDefault();
    userMovedFocus = true;
    for (let i = 0; i < items.length; i++) items[i].tabIndex = i === next ? 0 : -1;
    items[next]?.focus();
  };

  const onPointer = (e: PointerEvent) => {
    const target = e.target as Node;
    if (panel.contains(target) || props.trigger?.()?.contains(target)) return;
    props.onClose();
  };
  const onFocusIn = (e: FocusEvent) => {
    const target = e.target as Node | null;
    if (!target || panel.contains(target) || props.trigger?.()?.contains(target)) return;
    props.onClose();
  };
  const onKey = (e: KeyboardEvent) => {
    const active = document.activeElement;
    const insidePicker = !!active && (panel.contains(active) || !!props.trigger?.()?.contains(active));
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (!insidePicker) {
      if (e.key === "Escape" || e.key === "Tab") props.onClose();
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeAndRestore();
      return;
    }
    if (e.key === "Tab") {
      const inSearch = active instanceof HTMLInputElement && panel.contains(active);
      const inList = !!listEl?.contains(active);
      const inEffort = !!effortEl?.contains(active);
      const leaving =
        (e.shiftKey && !inEffort && !(inList && searchable())) ||
        (!e.shiftKey && (inEffort || (inList && (local() || !effortEl)))) ||
        (!inSearch && !inList && !inEffort);
      if (leaving) {
        e.preventDefault();
        e.stopPropagation();
        closeAndRestore();
      } else {
        userMovedFocus = true;
      }
    }
  };
  onSettled(() => {
    opener = props.trigger?.() ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    const fitHeight = () => {
      const anchor = panel.offsetParent?.getBoundingClientRect();
      if (!anchor) return;
      const available = Math.max(0, Math.floor(anchor.top - 16));
      panel.style.maxHeight = `${Math.min(460, available)}px`;
    };
    fitHeight();
    const ro = panel.offsetParent ? new ResizeObserver(fitHeight) : undefined;
    if (panel.offsetParent) ro?.observe(panel.offsetParent);
    window.addEventListener("resize", fitHeight);
    // Defer so the click that opened the picker does not close it.
    const listenTimer = setTimeout(() => {
      document.addEventListener("pointerdown", onPointer);
      document.addEventListener("focusin", onFocusIn, true);
    });
    document.addEventListener("keydown", onKey, true);
    const search = searchable() ? panel.querySelector<HTMLInputElement>("input") : null;
    if (search) search.focus();
    else focusSelectedModel();
    return () => {
      clearTimeout(listenTimer);
      ro?.disconnect();
      window.removeEventListener("resize", fitHeight);
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("keydown", onKey, true);
    };
  });

  // Once the async catalog resolves, focus the checked model only if focus hasn't moved (e.g. into Effort).
  createEffect(
    () => catalog(),
    (resolved) => {
      if (resolved && !userMovedFocus) {
        requestAnimationFrame(() => {
          const active = document.activeElement;
          const canMove = !active || active === document.body || active === opener || active === initialFocusEl;
          if (!userMovedFocus && canMove) {
            focusSelectedModel();
          }
        });
      }
    },
  );

  const Row = (row: { id: string; index: number; name: string; note: string }) => (
    <button
      type="button"
      role="menuitemradio"
      class="picker-item"
      aria-checked={selected() === row.id ? "true" : "false"}
      tabindex={selected() === row.id || (!hasSelectedModel() && row.index === 0) ? 0 : -1}
      onClick={() => pickModel(row.id)}
      onKeyDown={(e) => onModelKey(e, row.index)}
    >
      <span class="picker-text">
        <span class="picker-name">{row.name}</span>
        <Show when={row.note}>
          <span class="picker-note">{row.note}</span>
        </Show>
      </span>
      <Show when={selected() === row.id}>
        <CheckIcon />
      </Show>
    </button>
  );

  return (
    <div class="picker" ref={panel} role="menu" aria-label={`${PROVIDER_NAMES[props.agent.provider]} model`}>
      <div class="picker-section">{PROVIDER_NAMES[props.agent.provider]} model</div>
      <Show when={searchable()}>
        <input type="search" class="connector-search" aria-label="Search models" placeholder="Search models" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </Show>
      <div class="picker-list" ref={listEl}>
        <Show when={!local()}><Row id="" index={0} name="Default" note={defaultNote()} /></Show>
        <Show when={modelListHint(props.agent.provider, catalog(), "reopen this menu")}>
          {(hint) => <div class="picker-status">{hint()}</div>}
        </Show>
        <Show when={models().length && !shown().length}><div class="picker-status">No matching models.</div></Show>
        <For each={shown()}>{(model, idx) => <Row id={model.id} index={local() ? idx() : idx() + 1} name={model.name} note={model.description} />}</For>
      </div>
      <Show when={!local() && efforts().length}>
        <div class="picker-section">Effort</div>
        <div
          ref={effortEl}
          class="effort-row"
          role="group"
          aria-label="Effort"
          onFocusIn={() => {
            userMovedFocus = true;
          }}
        >
          <button
            type="button"
            role="menuitemradio"
            aria-checked={!effort() ? "true" : "false"}
            tabindex={!effort() || !efforts().includes(effort()) ? 0 : -1}
            class={{ on: !effort() }}
            onClick={() => props.onPick(selected(), "")}
            onKeyDown={(e) => {
              const all = ["", ...efforts()];
              rovingRadioKey(e, 0, all.length, (next) => props.onPick(selected(), all[next]), effortEl);
            }}
          >
            Default
          </button>
          <For each={efforts()}>
            {(level, index) => (
              <button
                type="button"
                role="menuitemradio"
                aria-checked={effort() === level ? "true" : "false"}
                tabindex={effort() === level ? 0 : -1}
                class={{ on: effort() === level }}
                onClick={() => props.onPick(selected(), level)}
                onKeyDown={(e) => {
                  const all = ["", ...efforts()];
                  rovingRadioKey(e, index() + 1, all.length, (next) => props.onPick(selected(), all[next]), effortEl);
                }}
              >
                {effortName(level)}
              </button>
            )}
          </For>
        </div>
        <Show when={efforts().includes("persistent")}>
          <div class="picker-status">Persistent keeps working on one long task and uses many more tokens.</div>
        </Show>
      </Show>
    </div>
  );
}
