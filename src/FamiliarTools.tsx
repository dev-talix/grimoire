import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createSignal, Match, Show, Switch } from "solid-js";
import { errorText, onMountAsync, type Agent } from "./api";
import { Page, Segmented } from "./ui";
import ChiefPanel from "./ChiefPanel";
import CollectionsPanel from "./CollectionsPanel";
import ComputerPanel from "./ComputerPanel";
import ProjectsPanel from "./ProjectsPanel";
import "./familiarTools.css";

const panels = [
  { value: "projects", label: "Projects" },
  { value: "chief", label: "Chief of staff" },
  { value: "marketplace", label: "Marketplace" },
  { value: "computer", label: "Computer" },
];

export default function FamiliarTools(props: { agents: Agent[]; onOpenAgent: (id: string) => void; onChanged: () => void }) {
  const [panel, setPanel] = createSignal("projects");
  return (
    <section class="familiar-tools">
      <div class="tools-nav" data-tauri-drag-region>
        <Segmented label="Familiar tools" value={panel()} options={panels} onChange={setPanel} />
      </div>
      <Switch>
        <Match when={panel() === "projects"}><ProjectsPanel agents={props.agents} /></Match>
        <Match when={panel() === "chief"}><ChiefPanel agents={props.agents} onOpenAgent={props.onOpenAgent} /></Match>
        <Match when={panel() === "marketplace"}><CollectionsPanel agents={props.agents} onChanged={props.onChanged} /></Match>
        <Match when={panel() === "computer"}>
          <Page title="Computer control">
            <div class="settings"><ComputerPanel agents={props.agents} /></div>
          </Page>
        </Match>
      </Switch>
    </section>
  );
}

/** Keep Stop reachable even when the person has left the computer panel. */
export function ComputerStop() {
  const [name, setName] = createSignal("");
  const [error, setError] = createSignal("");
  let version = 0;
  async function refresh() {
    const request = ++version;
    try {
      const { session } = await invoke<{ session: { name: string; asking: boolean } | null }>("computer_status");
      if (request === version) setName(session && !session.asking ? session.name : "");
    } catch (e) {
      if (name()) setError(errorText(e));
    }
  }
  onMountAsync(async (keep) => {
    keep(await listen("computer_changed", refresh));
    await refresh();
  });
  return (
    <Show when={name()}>
      <button class="nav-item danger" title={"End computer control for " + name()} onClick={() =>
        void invoke("computer_stop").then(refresh, (e) => setError(errorText(e)))
      }>Stop computer control</button>
      <Show when={error()}><p role="alert">{error()}</p></Show>
    </Show>
  );
}
