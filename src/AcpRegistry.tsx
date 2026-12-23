import { openUrl } from "@tauri-apps/plugin-opener";
import { createSignal, For, Show } from "solid-js";
import { api, createFetch, errorText, type AcpLaunch, type Provider } from "./api";
import { GlobeIcon, RefreshIcon } from "./icons";
import ProviderLogo from "./ProviderLogo";
import { appearance } from "./themeStore";
import { Sheet } from "./ui";

const brands: Partial<Record<string, Exclude<Provider, "acp">>> = {
  "antigravity-acp": "antigravity", "claude-acp": "claude", "codex-acp": "codex", gemini: "google", "github-copilot-cli": "copilot",
  "glm-acp-agent": "zai", "grok-build": "xai", kimi: "moonshotai", "kimi-code": "moonshotai",
  "minimax-code": "minimax", "mistral-vibe": "mistral", "muse-code": "muse", opencode: "opencode", "opencode-v2": "opencode",
};

function RegistryLogo(props: { id: string; name: string }) {
  const [missing, setMissing] = createSignal(false);
  return (
    <span class="connector-tile" aria-hidden="true">
      <Show when={Object.hasOwn(brands, props.id) && brands[props.id]} keyed fallback={
        <Show when={!missing() && /^[a-z0-9_-]+$/i.test(props.id)} fallback={props.name[0]}>
          <img class="provider-logo" alt="" loading="lazy" referrerpolicy="no-referrer"
            src={`https://cdn.agentclientprotocol.com/registry/v1/latest/${props.id}.svg`}
            style={{ filter: appearance() === "dark" ? "invert(1)" : "none" }} onError={() => setMissing(true)} />
        </Show>
      }>
        {(brand) => <ProviderLogo provider={brand} />}
      </Show>
    </span>
  );
}

function AgentCatalog(props: { onChoose: (launch: AcpLaunch) => void; onClose: () => void }) {
  const [refresh, setRefresh] = createSignal(0);
  const entries = createFetch(refresh, api.acpRegistry);
  const [query, setQuery] = createSignal("");
  const [error, setError] = createSignal("");
  const shown = () => entries()?.filter((e) => `${e.launch.name} ${e.id} ${e.description}`.toLowerCase().includes(query().trim().toLowerCase()));
  return (
    <Sheet wide label="ACP Registry" onClose={props.onClose}>
      <div class="connector-token">
        <div class="model-heading">
          <h1>ACP Registry</h1>
          <button class="ghost small" onClick={() => props.onChoose({ name: "", program: "", args: [], env: {} })}>Local ACP command</button>
        </div>
        <input type="search" class="connector-search acp-search" autofocus aria-label="Search agents" placeholder="Search agents" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
        <div class="model-heading">
          <span class="hint" role="status">
            {entries() === undefined ? "Loading registry…" : entries() === null ? "Couldn't load the registry. Check your connection and try again."
              : query().trim() ? `${shown()?.length} of ${entries()?.length} agents` : `${entries()?.length} agents for this Mac`}
          </span>
          <button class="icon-button" aria-label="Refresh registry" disabled={entries() === undefined} onClick={() => setRefresh((n) => n + 1)}><RefreshIcon /></button>
        </div>
        <Show when={entries()}>
          <div class="list acp-results">
            <For each={shown()} fallback={<p class="list-row hint">No matching agents.</p>}>{(entry) => (
              <div class="list-row">
                <RegistryLogo id={entry.id} name={entry.launch.name} />
                <div class="list-main">
                  <span class="list-title" title={`${entry.launch.name} · Registry version ${entry.version}`}>{entry.launch.name}</span>
                  <span class="list-sub" title={entry.description}>{entry.description || entry.launch.program}</span>
                </div>
                <div class="list-actions">
                  <Show when={entry.website}>{(url) => (
                    <button class="icon-button" title={url()} aria-label={`Website for ${entry.launch.name}`} onClick={() => openUrl(url()).catch((e) => setError(errorText(e)))}><GlobeIcon /></button>
                  )}</Show>
                  <button class="ghost small" aria-label={`Add ${entry.launch.name}`} onClick={() => props.onChoose(entry.launch)}>Add</button>
                </div>
              </div>
            )}</For>
          </div>
        </Show>
        <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
        <div class="model-heading">
          <span class="hint">You’ll review the command before adding an agent.</span>
          <button class="ghost small" onClick={props.onClose}>Close</button>
        </div>
      </div>
    </Sheet>
  );
}

function CommandForm(props: { launch: AcpLaunch; onClose: () => void; onSaved: () => void }) {
  const [name, setName] = createSignal(props.launch.name);
  const [program, setProgram] = createSignal(props.launch.program);
  const [args, setArgs] = createSignal(props.launch.args.join("\n"));
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const save = async (event: SubmitEvent) => {
    event.preventDefault();
    if (busy()) return;
    setBusy(true);
    setError("");
    try {
      const added = await api.addAcpAgent({ name: name().trim(), program: program().trim(), args: args().split("\n").filter((arg) => arg.trim()), env: props.launch.env });
      if (added) props.onSaved();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Sheet label="Add ACP agent" onClose={() => !busy() && props.onClose()}>
      <form class="connector-token" onSubmit={save}>
        <h1>Add ACP agent</h1>
        <p class="hint">Only add agents you trust. This command can read and change files anywhere your Mac account can, and send data over the network.</p>
        <label class="field"><span>Agent name</span><input required value={name()} onInput={(e) => setName(e.currentTarget.value)} /></label>
        <label class="field"><span>Executable</span><input required spellcheck={false} placeholder="Command name or absolute path" value={program()} onInput={(e) => setProgram(e.currentTarget.value)} /></label>
        <label class="field"><span>Arguments, one per line</span><textarea rows={3} spellcheck={false} value={args()} onInput={(e) => setArgs(e.currentTarget.value)} /></label>
        <For each={Object.entries(props.launch.env)}>{([key, value]) => <code>{key}={value}</code>}</For>
        <p class="hint">
          {/(^|\/)(npx|uvx)$/.test(program()) ? "The runner may download and run packages on first use." : "Install the executable on this Mac first."}
          {" "}Sign in through Terminal. Grimoire saves arguments in plain text, so leave out keys and passwords.
        </p>
        <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
        <div class="form-actions">
          <button type="button" class="ghost" disabled={busy()} onClick={props.onClose}>Cancel</button>
          <button class="primary" disabled={busy() || !name().trim() || !program().trim()}>Review command</button>
        </div>
      </form>
    </Sheet>
  );
}

export default function AcpRegistry(props: { refresh: number }) {
  const [revision, setRevision] = createSignal(0);
  const saved = createFetch(() => [props.refresh, revision()], () => api.listModels("acp"));
  const [browse, setBrowse] = createSignal(false);
  const [draft, setDraft] = createSignal<AcpLaunch>();
  const [removing, setRemoving] = createSignal("");
  const [error, setError] = createSignal("");
  const remove = async (id: string) => {
    setError("");
    try {
      await api.removeAcpAgent(id);
      setRemoving("");
      setRevision((n) => n + 1);
    } catch (err) {
      setError(errorText(err));
    }
  };
  return (
    <>
      <h2 class="section-title">ACP Registry</h2>
      <div class="list">
        <div class="list-row connector-row">
          <div class="list-main">
            <span class="list-title">Agents on this Mac</span>
            <span class="settings-detail">
              {saved()?.length ? "Choose ACP when summoning a familiar to use a saved agent." : "Browse the registry or add a local command. ACP agents require full access."}
            </span>
          </div>
          <button class="ghost small" onClick={() => setBrowse(true)}>Browse agents</button>
        </div>
        <For each={saved()}>{(agent) => (
          <div class="list-row connector-row">
            <div class="list-main">
              <span class="list-title">{agent.name}</span>
              <Show when={removing() === agent.id} fallback={<span class="list-sub" title={agent.description}>{agent.description}</span>}>
                <span class="settings-detail">This stops active turns. Choose another agent to resume.</span>
              </Show>
            </div>
            <Show when={removing() === agent.id} fallback={<button class="ghost small" onClick={() => setRemoving(agent.id)}>Remove</button>}>
              <button class="ghost small" onClick={() => setRemoving("")}>Cancel</button>
              <button class="ghost small" onClick={() => void remove(agent.id)}>Confirm removal</button>
            </Show>
          </div>
        )}</For>
      </div>
      <Show when={error() || saved() === null}><p role="alert" class="error-box">{error() || "Couldn't load saved agents. Try refreshing."}</p></Show>
      <Show when={browse()}>
        <AgentCatalog onClose={() => setBrowse(false)} onChoose={(launch) => { setBrowse(false); setDraft(launch); }} />
      </Show>
      <Show when={draft()} keyed>{(launch) => (
        <CommandForm launch={launch} onClose={() => setDraft(undefined)} onSaved={() => { setDraft(undefined); setRevision((n) => n + 1); }} />
      )}</Show>
    </>
  );
}
