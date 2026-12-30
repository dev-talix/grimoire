import { createSignal, For, Show } from "solid-js";
import { api, errorText, type Agent } from "./api";
import { parseRemoteId } from "./linked";
import { familiarSourceLine } from "./mailbox";
import { createLinkedTools, type ToolOptions } from "./toolChoices";
import { Toggle } from "./ui";
import "./connectors.css";

function ToolRow(props: { name: string; detail?: string; read?: boolean; on: boolean; disabled?: boolean; change: (on: boolean) => void }) {
  return (
    <div class="list-row">
      <div class="list-main">
        <span class="list-title" title={props.name}>{props.name}</span>
        <Show when={props.detail}>
          <span class="list-sub" title={props.detail} style={{ "white-space": "normal", "overflow-wrap": "anywhere" }}>{props.detail}</span>
        </Show>
      </div>
      <Toggle label={`${props.read ? "Read" : "Use"} ${props.name}`} checked={props.on} disabled={props.disabled} onChange={props.change} />
    </div>
  );
}

export function ToolFields(props: { value: ToolOptions; onChange: (value: ToolOptions) => void; mac?: string; saving: boolean }) {
  const where = () => props.mac ? ` on ${props.mac}` : "";
  const change = <K extends keyof ToolOptions>(group: K, item: ToolOptions[K][number], on: boolean) => {
    const rows = props.value[group].map((row) => row === item ? { ...row, on } : row);
    props.onChange({ ...props.value, [group]: rows });
  };
  return (
    <>
      <div class="field wide">
        <span>Mac apps</span>
        <div class="list connector-toggles">
          <For each={props.value.macApps} keyed={(a) => a.id}>
            {(app) => (
              <ToolRow name={app().name} detail={app().description} on={app().on} disabled={props.saving}
                change={(on) => change("macApps", app(), on)} />
            )}
          </For>
        </div>
        <p class="hint">Changes take effect on the next turn. macOS asks for permission{where()} the first time a familiar uses each app.</p>
      </div>

      <div class="field wide">
        <span>Gmail and Slack</span>
        <div class="list connector-toggles">
          <For each={props.value.sources} keyed={(s) => s.source}>
            {(source) => (
              <ToolRow name={source().name} read on={source().on}
                detail={!source().account && props.mac ? `Connect in Settings › Channels on ${props.mac}` : familiarSourceLine(source())}
                disabled={props.saving || (!source().account && !source().on)}
                change={(on) => change("sources", source(), on)} />
            )}
          </For>
        </div>
        <p class="hint">Read only. Replies go to Drafts{where()} for you to send.</p>
      </div>

      <div class="field wide">
        <span>Connectors</span>
        <Show when={props.value.connectors.length} fallback={<p class="hint">Add hosted servers like Linear or Notion in Settings › Connectors{where()}.</p>}>
          <div class="list connector-toggles">
            <For each={props.value.connectors} keyed={(c) => c.id}>
              {(c) => (
                <ToolRow name={c().name} on={c().on}
                  detail={c().signedIn ? `Signed in${where()}` : `Sign in under Settings › Connectors${where()}`}
                  disabled={props.saving || (!!props.mac && !c().signedIn && !c().on)}
                  change={(on) => change("connectors", c(), on)} />
              )}
            </For>
          </div>
        </Show>
      </div>

      <div class="field wide">
        <span>Skills</span>
        <Show when={props.value.skills.length} fallback={<p class="hint">Add skills in Settings › Skills{where()}. Familiars can save their own too.</p>}>
          <div class="list connector-toggles">
            <For each={props.value.skills} keyed={(s) => s.name}>
              {(s) => (
                <ToolRow name={s().name} detail={s().description} on={s().on} disabled={props.saving}
                  change={(on) => change("skills", s(), on)} />
              )}
            </For>
          </div>
        </Show>
      </div>
    </>
  );
}

export function LinkedToolFields(props: { tools: ReturnType<typeof createLinkedTools>; mac: string; saving: boolean; onReload: () => void }) {
  const message = () => {
    const current = props.tools.state();
    if (!current) return `Loading tools from ${props.mac}…`;
    if ("error" in current) return current.error;
    if ("unsupported" in current) return `Update Grimoire on ${props.mac} to configure tools from here.`;
    return `Sign in and approve requests on ${props.mac}.`;
  };
  return (
    <>
      <div class="field wide linked-tools">
        <div class="model-heading">
          <span>Tools on {props.mac}</span>
          <button type="button" class="ghost small" disabled={props.saving || !props.tools.state()} onClick={() => {
            props.onReload();
            props.tools.reload();
          }}>Reload tools</button>
        </div>
        <p class="hint" role="status">{message()}</p>
      </div>
      <Show when={props.tools.value()}>
        {(value) => <ToolFields value={value()} onChange={props.tools.edit} mac={props.mac} saving={props.saving} />}
      </Show>
    </>
  );
}

export function LinkedToolSettings(props: { agent: Agent; onClose: () => void }) {
  const id = props.agent.id;
  const target = parseRemoteId(id)!;
  const home = () => props.agent.home!;
  const tools = createLinkedTools(() => target.peerId, target.agentId, () => home().online);
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    const changes = tools.changes();
    if (saving() || !home().online || !changes) return;
    setSaving(true);
    setError("");
    try {
      await api.linkSetFamiliarTools(id, changes);
      props.onClose();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };
  return (
    <form class="agent-form editing" onSubmit={submit}>
      <div class="agent-form-head"><h1>{props.agent.name} settings</h1></div>
      <div class="form-grid">
        <Show when={home().online} fallback={<p class="field wide hint" role="status">{home().name} is offline. Reconnect to change tools.</p>}>
          <LinkedToolFields tools={tools} mac={home().name} saving={saving()} onReload={() => setError("")} />
        </Show>
      </div>
      <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
      <div class="form-actions">
        <span class="spacer" />
        <button type="button" class="ghost" onClick={props.onClose}>Cancel</button>
        <button class="primary" type="submit" disabled={saving() || !home().online || !tools.changes()}>Save changes</button>
      </div>
    </form>
  );
}
