import { createSignal, For, onSettled, Show } from "solid-js";
import { createFetch, isCloud, isTextOnly, PROVIDER_NAMES, type Agent, type ModelOption } from "./api";
import { CheckIcon } from "./icons";
import { effortName, modelCatalog, modelListHint, modelName } from "./models";

export default function ModelPicker(props: {
  agent: Agent;
  onPick: (model: string, effort: string) => void;
  onClose: () => void;
}) {
  const local = () => isTextOnly(props.agent.provider);
  const cloud = () => isCloud(props.agent.provider);
  const [query, setQuery] = createSignal("");
  const catalog = createFetch(() => props.agent.provider, modelCatalog);
  let panel!: HTMLDivElement;

  const models = () => catalog() ?? [];
  const shown = () => models().filter((m) => `${m.name} ${m.id}`.toLowerCase().includes(query().trim().toLowerCase()));
  const selected = () => props.agent.model ?? "";
  const effort = () => props.agent.effort ?? "";
  const current = (): ModelOption | undefined =>
    models().find((m) => m.id === selected()) ?? (selected() ? undefined : models().find((m) => m.isDefault));
  const efforts = () => current()?.efforts ?? ["low", "medium", "high", "xhigh", "max"];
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

  const onPointer = (e: PointerEvent) => {
    if (!panel.contains(e.target as Node)) props.onClose();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      props.onClose();
    }
  };
  onSettled(() => {
    // Defer so the click that opened the picker does not close it.
    const listenTimer = setTimeout(() => document.addEventListener("pointerdown", onPointer));
    document.addEventListener("keydown", onKey, true);
    panel.querySelector<HTMLElement>("input, [aria-checked='true']")?.focus();
    return () => {
      clearTimeout(listenTimer);
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("keydown", onKey, true);
    };
  });

  const Row = (row: { id: string; name: string; note: string }) => (
    <button
      type="button"
      role="menuitemradio"
      class="picker-item"
      aria-checked={selected() === row.id ? "true" : "false"}
      onClick={() => pickModel(row.id)}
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
      <Show when={cloud()}>
        <input type="search" class="connector-search" aria-label="Search models" placeholder="Search models" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </Show>
      <div class="picker-list">
        <Show when={!local()}><Row id="" name="Default" note={defaultNote()} /></Show>
        <Show when={modelListHint(props.agent.provider, catalog(), "reopen this menu")}>
          {(hint) => <div class="picker-status">{hint()}</div>}
        </Show>
        <Show when={models().length && !shown().length}><div class="picker-status">No matching models.</div></Show>
        <For each={shown()}>{(model) => <Row id={model.id} name={model.name} note={model.description} />}</For>
      </div>
      <Show when={!local()}>
        <div class="picker-section">Effort</div>
        <div class="effort-row" role="radiogroup" aria-label="Effort">
          <button type="button" role="radio" aria-checked={!effort() ? "true" : "false"} class={{ on: !effort() }} onClick={() => props.onPick(selected(), "")}>
            Default
          </button>
          <For each={efforts()}>
            {(level) => (
              <button
                type="button"
                role="radio"
                aria-checked={effort() === level ? "true" : "false"}
                class={{ on: effort() === level }}
                onClick={() => props.onPick(selected(), level)}
              >
                {effortName(level)}
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}
