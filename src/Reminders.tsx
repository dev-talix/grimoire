import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createSignal, For, Show } from "solid-js";
import { errorText, onEvent, onMountAsync, type Agent } from "./api";
import { BellIcon } from "./icons";

interface Reminder {
  id: string;
  agentId: string;
  message: string;
  dueAt: number;
  delivered: boolean;
}

export function createReminders() {
  const [rows, setRows] = createSignal<Reminder[]>([]);
  const [error, setError] = createSignal("");
  let version = 0;
  async function refresh() {
    const request = ++version;
    try {
      const result = await invoke<Reminder[]>("list_reminders");
      if (version === request) {
        setRows(result);
        setError("");
      }
    } catch (e) {
      if (version === request) setError(errorText(e));
    }
  }
  onMountAsync(async (keep) => {
    keep(await listen("reminders_changed", refresh));
    keep(await onEvent("agents_changed", refresh));
    await refresh();
  });
  async function dismiss(id: string) {
    try {
      await invoke("dismiss_reminder", { id });
      await refresh();
    } catch (e) {
      setError(errorText(e));
    }
  }
  return { rows, error, dismiss, due: () => rows().filter((row) => row.delivered).length };
}

export function Reminders(props: { reminders: ReturnType<typeof createReminders>; agents: Agent[] }) {
  const [cancel, setCancel] = createSignal("");
  return (
    <>
      <Show when={props.reminders.error()}>
        <p role="alert" class="error-box">{props.reminders.error()}</p>
      </Show>
      <Show when={props.reminders.rows().length}>
        <section class="routine-group" aria-label="One-time reminders">
          <h2 class="reminder-heading"><BellIcon /> One-time reminders</h2>
          <div class="list">
            <For each={props.reminders.rows()}>
              {(row) => (
                <div class="list-row">
                  <div class="list-main">
                    <span class="reminder-text">{row.message}</span>
                    <span class="list-sub">
                      {row.delivered ? "Due · " : ""}
                      {new Date(row.dueAt).toLocaleString()} · {props.agents.find((a) => a.id === row.agentId)?.name}
                    </span>
                  </div>
                  <Show when={!row.delivered && cancel() === row.id} fallback={
                    <button class="ghost small" onClick={() => row.delivered ? void props.reminders.dismiss(row.id) : setCancel(row.id)}>
                      {row.delivered ? "Dismiss" : "Cancel"}
                    </button>
                  }>
                    <button class="ghost small" onClick={() => setCancel("")}>Keep</button>
                    <button class="danger small" onClick={() => void props.reminders.dismiss(row.id)}>Cancel reminder</button>
                  </Show>
                </div>
              )}
            </For>
          </div>
        </section>
      </Show>
    </>
  );
}
