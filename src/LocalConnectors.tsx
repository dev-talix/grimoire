import { listen } from "@tauri-apps/api/event";
import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, onEvent, onMountAsync, type Agent } from "./api";
import { eligibleAgents, localApi, localStatus, LOCAL_CONNECTORS_CHANGED, parseArgs, parseEnv, type LocalPreset, type LocalServer } from "./localServers";
import { ConfirmAction } from "./Shield";
import { Toggle } from "./ui";
import "./connectors.css";
import "./localServers.css";

/**
 * Local MCP servers the person installed on this Mac, and which familiars use each one. Nothing here
 * runs a server: Grimoire only checks that the executable is there, and a familiar's CLI starts it in
 * that familiar's main chat.
 */
export default function LocalConnectors(props: { agents: Agent[] }) {
  const [servers, setServers] = createSignal<LocalServer[]>([]);
  const [presets, setPresets] = createSignal<LocalPreset[]>([]);
  const [error, setError] = createSignal("");
  const [open, setOpen] = createSignal<string | null>(null);
  const [confirmRemove, setConfirmRemove] = createSignal<string | null>(null);
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  const load = () => localApi.list().then(setServers, (e) => setError(errorText(e)));
  onMountAsync(async (keep) => {
    keep(await listen(LOCAL_CONNECTORS_CHANGED, () => void load()));
    keep(await onEvent("agents_changed", () => void load()));
    setPresets(await localApi.presets());
    await load();
  });

  const eligible = createMemo(() => eligibleAgents(props.agents));
  const names = createMemo(() => Object.fromEntries(props.agents.map((a) => [a.id, a.name])));

  const run = async (action: () => Promise<unknown>) => {
    setError("");
    try {
      await action();
      await load();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const [grant, setGrant] = createSignal<{ server: LocalServer; agent: Agent } | null>(null);
  const toggle = (server: LocalServer, agent: Agent, on: boolean) => {
    if (on) setGrant({ server, agent });
    else void run(() => localApi.setAccess(server.id, server.agents.filter((id) => id !== agent.id)));
  };
  const allow = () => {
    const pending = grant();
    if (!pending) return;
    setGrant(null);
    const latest = servers().find((s) => s.id === pending.server.id);
    if (latest) void run(() => localApi.setAccess(latest.id, [...latest.agents, pending.agent.id]));
  };

  const remove = (s: LocalServer) => {
    if (confirmRemove() !== s.id) {
      setConfirmRemove(s.id);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirmRemove(null), 4000);
      return;
    }
    setConfirmRemove(null);
    void run(() => localApi.remove(s.id));
  };

  return (
    <div class="local-connectors">
      <Show when={grant()}>
        {(g) => (
          <ConfirmAction title={`Allow ${g().agent.name} to use ${g().server.name}?`}
            detail="This program runs outside the chat sandbox. It can use all its tools, including writes and sends, without another prompt."
            text={[g().server.command, ...g().server.args, ...g().server.env.map((name) => `Variable: ${name}`)].join("\n")}
            action="Allow tools" onCancel={() => setGrant(null)} onConfirm={allow} />
        )}
      </Show>
      <h2 class="section-title">Local servers</h2>
      <p class="settings-detail">
        Use an installed MCP server with Claude or Codex on this Mac. Choose a trusted program and give each familiar only the access it needs.
      </p>
      <Show when={error()}>
        <p class="error-box settings-error" role="alert">
          {error()}
        </p>
      </Show>

      <Show when={servers().length > 0}>
        <div class="list">
          <For each={servers()}>
            {(s) => (
              <div class="local-server">
                <div class="list-row connector-row">
                  <span class={["connector-tile", { on: !s.problem && !s.missingEnv.length && s.agents.length > 0 }]} aria-hidden="true">
                    {s.name.charAt(0).toUpperCase()}
                  </span>
                  <div class="list-main">
                    <span class="list-title">{s.name}</span>
                    <span class="list-sub" title={[s.command, ...s.args].join(" ")}>
                      {localStatus(s, names())}
                    </span>
                  </div>
                  <div class="list-actions">
                    <button type="button" class="ghost small" aria-expanded={open() === s.id ? "true" : "false"} onClick={() => void setOpen(open() === s.id ? null : s.id)}>
                      Familiars
                    </button>
                    <button type="button" class="ghost small danger" onClick={() => remove(s)}>
                      {confirmRemove() === s.id ? "Click again" : "Remove"}
                    </button>
                  </div>
                </div>
                <Show when={open() === s.id}>
                  <div class="local-server-detail">
                    <code class="local-command">{[s.command, ...s.args].join("  ")}</code>
                    <Show when={s.env.length}>
                      <p class="hint">Passes on {s.env.join(", ")} from Grimoire's environment. Grimoire never stores the values.</p>
                    </Show>
                    <div class="list connector-toggles">
                      <For
                        each={eligible()}
                        fallback={
                          <div class="list-row">
                            <p class="hint">Local servers work with Claude and Codex familiars on this Mac. You don't have one yet.</p>
                          </div>
                        }
                      >
                        {(a) => (
                          <div class="list-row">
                            <div class="list-main">
                              <span class="list-title">{a.name}</span>
                              <span class="list-sub">Tools appear as {s.key} in its main chat</span>
                            </div>
                            <Toggle label={`${a.name} uses ${s.name}`} checked={s.agents.includes(a.id)} onChange={(on) => toggle(s, a, on)} />
                          </div>
                        )}
                      </For>
                    </div>
                  </div>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>

      <AddForm presets={presets()} onAdded={() => void load()} />
    </div>
  );
}

function AddForm(props: { presets: LocalPreset[]; onAdded: () => void }) {
  const [presetId, setPresetId] = createSignal("");
  const [command, setCommand] = createSignal("");
  const [args, setArgs] = createSignal("");
  const [env, setEnv] = createSignal("");
  const [name, setName] = createSignal("");
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const preset = createMemo(() => props.presets.find((p) => p.id === presetId()));

  const choose = (id: string) => {
    setPresetId(id);
    const p = props.presets.find((x) => x.id === id);
    setArgs(p ? p.args.join("\n") : "");
    setEnv(p ? p.env.join(", ") : "");
  };

  const add = async (e: SubmitEvent) => {
    e.preventDefault();
    setSaving(true);
    setError("");
    try {
      await localApi.add({ preset: presetId() || undefined, name: name().trim() || undefined, command: command().trim(), args: parseArgs(args()), env: parseEnv(env()) });
      setCommand("");
      setName("");
      choose("");
      props.onAdded();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <h2 class="section-title">Add a local server</h2>
      <form class="list local-add" onSubmit={add}>
        <div class="list-row">
          <label class="field">
            <span>Server</span>
            <select value={presetId()} onChange={(e) => choose(e.currentTarget.value)}>
              <option value="">Your own server</option>
              <For each={props.presets}>{(p) => <option value={p.id}>{p.name}</option>}</For>
            </select>
          </label>
          <label class="field connector-name">
            <span>Name</span>
            <input value={name()} onInput={(e) => setName(e.currentTarget.value)} placeholder={preset()?.name ?? "Optional"} maxlength={40} />
          </label>
        </div>
        <Show when={preset()}>
          {(p) => (
            <div class="list-row">
              <p class="hint">
                {p().description}. {p().setup}{" "}
                <a href={p().docs} onClick={(e) => (e.preventDefault(), void api.openConnectorGuide("local:" + p().id).catch((err) => setError(errorText(err))))}>
                  Setup docs
                </a>
              </p>
            </div>
          )}
        </Show>
        <div class="list-row">
          <label class="field">
            <span>Executable</span>
            <input
              value={command()}
              onInput={(e) => setCommand(e.currentTarget.value)}
              placeholder={`/full/path/to/${preset()?.executable ?? "server"}`}
              autocapitalize="off"
              autocorrect="off"
              spellcheck={false}
              required
            />
          </label>
        </div>
        <div class="list-row">
          <label class="field">
            <span>Arguments, one per line</span>
            <textarea rows={3} value={args()} onInput={(e) => setArgs(e.currentTarget.value)} autocapitalize="off" autocorrect="off" spellcheck={false} />
          </label>
          <label class="field">
            <span>Environment variable names</span>
            <input value={env()} onInput={(e) => setEnv(e.currentTarget.value)} placeholder="None" autocapitalize="off" autocorrect="off" spellcheck={false} />
          </label>
        </div>
        <Show when={error()}>
          <div class="list-row">
            <p class="error-box" role="alert">
              {error()}
            </p>
          </div>
        </Show>
        <div class="list-row local-add-actions">
          <p class="hint">Keep keys out of the arguments and name a variable instead. Adding a server only checks the file. Each familiar starts with access off.</p>
          <button type="submit" class="ghost" disabled={saving() || !command().trim()}>
            Add
          </button>
        </div>
      </form>
    </>
  );
}
