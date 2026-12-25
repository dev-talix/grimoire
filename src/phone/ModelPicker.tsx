import { createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { CheckIcon } from "../icons";
import { errorText, useMac, type Familiar, type ModelList } from "./api";
import { currentModel, displayModel, PROVIDER_LABELS } from "./logic";
import { haptic } from "./native";

/** The model under a familiar's name, which opens the models its provider lists on the Mac. */
export function ModelPicker(props: { familiar: Familiar; busy: boolean; onSaved: (f: Familiar) => void }) {
  const api = useMac();
  const [open, setOpen] = createSignal(false);
  const [list, setList] = createSignal<ModelList | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [saving, setSaving] = createSignal("");
  const [error, setError] = createSignal("");
  const panelId = createUniqueId();
  const titleId = createUniqueId();
  const label = () => displayModel(props.familiar.model, props.familiar.provider);
  const current = () => {
    const l = list();
    return l ? currentModel(l.models, l.selected, l.active) : "";
  };
  let trigger!: HTMLButtonElement;
  let panel: HTMLDivElement | undefined;
  let request = 0;

  const load = async () => {
    const req = ++request;
    setLoading(true);
    setError("");
    try {
      const next = await api.models(props.familiar.id);
      if (req !== request) return;
      setList(next);
      if (!next.models.length) setError(`${PROVIDER_LABELS[props.familiar.provider] ?? props.familiar.provider} lists no models on your Mac.`);
      requestAnimationFrame(() => {
        if (!open() || !panel) return;
        const item = panel.querySelector<HTMLButtonElement>('[aria-current="true"]') ?? panel.querySelector<HTMLButtonElement>(".model-option");
        item?.focus();
        item?.scrollIntoView({ block: "nearest" });
      });
    } catch (e) {
      if (req === request) setError(errorText(e));
    } finally {
      if (req === request) setLoading(false);
    }
  };

  const close = (refocus: boolean) => {
    if (!open()) return;
    request++;
    listen(false);
    setOpen(false);
    setLoading(false);
    setError("");
    if (refocus) trigger.focus();
  };

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      close(true);
    }
  };
  const onOutside = (e: Event) => {
    const target = e.target as Node | null;
    if (target && !panel?.contains(target) && !trigger.contains(target)) close(false);
  };
  const listen = (on: boolean) => {
    if (on) {
      document.addEventListener("keydown", onKey);
      document.addEventListener("pointerdown", onOutside);
      document.addEventListener("focusin", onOutside);
    } else {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onOutside);
      document.removeEventListener("focusin", onOutside);
    }
  };
  onCleanup(() => listen(false));

  const toggle = () => {
    if (open()) return close(true);
    setOpen(true);
    listen(true);
    void load();
  };

  const pick = async (id: string) => {
    if (saving()) return;
    if (id === current()) return close(true);
    setSaving(id);
    setError("");
    try {
      const saved = await api.setModel(props.familiar.id, id);
      props.onSaved(saved);
      haptic("success");
      close(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving("");
    }
  };

  return (
    <>
      <p class="conversation-model">
        <Show when={props.busy}><span>Working… ·</span></Show>
        <button
          ref={trigger}
          type="button"
          class="model-trigger"
          aria-label={`Model: ${label()}. Change model`}
          aria-expanded={open() ? "true" : "false"}
          aria-controls={panelId}
          onClick={toggle}
        >
          <span class="model-trigger-name">{label()}</span>
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M2 3.5 5 6.5 8 3.5" />
          </svg>
        </button>
      </p>
      <Show when={open()}>
        <div class="model-panel" id={panelId} ref={panel}>
          <p class="model-panel-title" id={titleId}>{PROVIDER_LABELS[props.familiar.provider] ?? props.familiar.provider} models</p>
          <Show when={loading() && !list()}><p class="hint" role="status">Checking models…</p></Show>
          <Show when={error()}>
            <p class="error-box" role="alert">{error()}</p>
          </Show>
          <Show when={error() && !list()?.models.length && !loading()}>
            <button type="button" class="ghost" onClick={() => void load()}>Try again</button>
          </Show>
          <Show when={list()?.models.length}>
            <ul class="model-list" aria-labelledby={titleId}>
              <For each={list()!.models}>
                {(m) => (
                  <li>
                    <button
                      type="button"
                      class="model-option"
                      aria-current={m.id === current() ? "true" : undefined}
                      disabled={!!saving()}
                      onClick={() => void pick(m.id)}
                    >
                      <span class="model-option-text">
                        <span class="model-option-name">{m.name}</span>
                        <Show when={saving() === m.id ? "Saving…" : m.description}>
                          {(note) => <span class="model-option-note">{note()}</span>}
                        </Show>
                      </span>
                      <Show when={m.id === current()}><CheckIcon /></Show>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </div>
      </Show>
    </>
  );
}
