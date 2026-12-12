import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, onEvent, onMountAsync, type Agent } from "./api";
import { addedFor, connectorStatus, filterCatalog, filterElsewhere, type CatalogEntry, type Connector, type Elsewhere } from "./connectors";
import { PALETTE } from "./avatar";
import { Page, Sheet } from "./ui";
import LocalConnectors from "./LocalConnectors";
import "./connectors.css";

function Tile(props: { name: string; on?: boolean }) {
  return (
    <span class={["connector-tile", { on: props.on }]} style={{ "--tint": PALETTE[props.name.charCodeAt(0) % PALETTE.length].value }} aria-hidden="true">
      {props.name.charAt(0).toUpperCase()}
    </span>
  );
}

const SECTION_LABELS: Record<NonNullable<Elsewhere["section"]>, string> = { channels: "Channels", skills: "Skills", links: "Linked Macs" };

export default function ConnectorsPage(props: { agents: Agent[]; onOpenSection?: (section: NonNullable<Elsewhere["section"]>) => void }) {
  const [connectors, setConnectors] = createSignal<Connector[]>([]);
  const [catalog, setCatalog] = createSignal<CatalogEntry[]>([]);
  const [error, setError] = createSignal("");
  // The connector whose browser sign-in is under way.
  const [signingIn, setSigningIn] = createSignal<string | null>(null);
  const [tokenFor, setTokenFor] = createSignal<Connector | null>(null);
  const [confirmRemove, setConfirmRemove] = createSignal<string | null>(null);
  const [url, setUrl] = createSignal("");
  const [name, setName] = createSignal("");
  const [adding, setAdding] = createSignal(false);
  const [query, setQuery] = createSignal("");
  let search: HTMLInputElement | undefined;
  let address: HTMLInputElement | undefined;
  let local: HTMLDivElement | undefined;
  const showLocal = () => {
    local?.focus({ preventScroll: true });
    local?.scrollIntoView({ block: "start" });
  };
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  const load = () => api.listConnectors().then(setConnectors, (e) => setError(errorText(e)));
  onMountAsync(async (keep) => {
    keep(await onEvent("connectors_changed", () => void load()));
    keep(await onEvent("agents_changed", () => void load()));
    setCatalog(await api.connectorCatalog());
    await load();
  });

  const names = createMemo(() => Object.fromEntries(props.agents.map((a) => [a.id, a.name])));
  const available = createMemo(() => catalog().filter((e) => !addedFor(e, connectors())));
  const shown = createMemo(() => filterCatalog(available(), query()));
  const elsewhere = createMemo(() => filterElsewhere(query()));
  const openDocs = (id: string) => void api.openConnectorGuide(id).catch((e) => setError(errorText(e)));
  const entryFor = (c: Connector) => catalog().find((e) => addedFor(e, [c]));

  const run = async (action: () => Promise<unknown>) => {
    setError("");
    try {
      await action();
      await load();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const signIn = (c: Connector) =>
    run(async () => {
      setSigningIn(c.id);
      try {
        await api.connectorSignIn(c.id);
      } finally {
        setSigningIn(null);
      }
    });

  const remove = (c: Connector) => {
    if (confirmRemove() !== c.id) {
      setConfirmRemove(c.id);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirmRemove(null), 4000);
      return;
    }
    setConfirmRemove(null);
    void run(() => api.removeConnector(c.id));
  };

  const addByUrl = (e: SubmitEvent) => {
    e.preventDefault();
    setAdding(true);
    void run(async () => {
      await api.addConnector({ url: url(), name: name().trim() || undefined });
      setUrl("");
      setName("");
    }).finally(() => setAdding(false));
  };

  return (
    <Page title="Connectors">
      <div class="settings connectors">
        <p class="settings-detail">
          Choose a hosted service, a private server URL or a program installed on this Mac. You decide which familiars can use each connection.
        </p>
        <nav class="connector-jumps" aria-label="Connector setup">
          <button class="ghost small" onClick={() => search?.focus()}>Search {catalog().length || ""} services</button>
          <button class="ghost small" onClick={() => address?.focus()}>Add by URL</button>
          <button class="ghost small" onClick={showLocal}>Local servers</button>
        </nav>
        <Show when={error()}>
          <p class="error-box settings-error" role="alert">
            {error()}
          </p>
        </Show>

        <Show when={connectors().length > 0}>
          <h2 class="section-title">Added</h2>
          <div class="list">
            <For each={connectors()}>
              {(c) => (
                <div class="list-row connector-row">
                  <Tile name={c.name} on={!!c.auth} />
                  <div class="list-main">
                    <span class="list-title">{c.name}</span>
                    <span class="list-sub" title={c.url}>
                      {signingIn() === c.id ? "Finish signing in in your browser…" : connectorStatus(c, names())}
                    </span>
                  </div>
                  <div class="list-actions">
                    <Show
                      when={c.auth}
                      fallback={
                        <>
                          <button type="button" class="ghost small" onClick={() => setTokenFor(c)}>
                            Use a token
                          </button>
                          <Show when={!entryFor(c)?.tokenHelp}>
                            <button type="button" class="primary small" disabled={signingIn() !== null} onClick={() => void signIn(c)}>
                              Sign in
                            </button>
                          </Show>
                        </>
                      }
                    >
                      <button type="button" class="ghost small" onClick={() => void run(() => api.connectorSignOut(c.id))}>
                        Sign out
                      </button>
                    </Show>
                    <button type="button" class="ghost small danger" onClick={() => remove(c)}>
                      {confirmRemove() === c.id ? "Click again" : "Remove"}
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        <Show when={catalog().length > 0}>
          <h2 class="section-title">Catalog</h2>
          <input
            ref={search}
            class="connector-search"
            type="search"
            placeholder="Search connectors, like Gmail or Sentry"
            aria-label="Search connectors"
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
          />
          <div class="connector-catalog">
            <For
              each={shown()}
              fallback={
                <Show when={elsewhere().length === 0}>
                  <div class="list-row">
                    <p class="hint">No match. Add a trusted MCP server by URL or choose a program under Local servers.</p>
                  </div>
                </Show>
              }
            >
              {(entry) => (
                <div class="list-row connector-row">
                  <Tile name={entry.name} />
                  <div class="list-main">
                    <span class="list-title">{entry.name}</span>
                    <span class="list-sub">{entry.tokenHelp ? `${entry.description}. Requires a token.` : entry.description}</span>
                  </div>
                  <div class="list-actions">
                    <Show when={entry.docs}>
                      <button type="button" class="connector-guide" aria-label={`${entry.name} setup guide`} onClick={() => openDocs(entry.id)}>
                        Guide
                      </button>
                    </Show>
                    <button type="button" class="ghost small" onClick={() => void run(() => api.addConnector({ catalogId: entry.id }))}>
                      Add
                    </button>
                  </div>
                </div>
              )}
            </For>
            <For each={elsewhere()}>
              {(item) => (
                <div class="list-row connector-row connector-elsewhere">
                  <Tile name={item.name} />
                  <div class="list-main">
                    <span class="list-title">{item.name}</span>
                    <span class="list-sub">{item.detail}</span>
                  </div>
                  <Show when={item.setup}>
                    {(setup) => <button type="button" class="ghost small" onClick={() => setup() === "local" ? showLocal() : address?.focus()}>
                      {setup() === "local" ? "Local servers" : "Add by URL"}
                    </button>}
                  </Show>
                  <Show when={item.section && props.onOpenSection ? item.section : undefined}>
                    {(section) => (
                      <button type="button" class="ghost small" onClick={() => props.onOpenSection?.(section())}>
                        Open {SECTION_LABELS[section()]}
                      </button>
                    )}
                  </Show>
                </div>
              )}
            </For>
          </div>
        </Show>

        <h2 class="section-title">Add by URL</h2>
        <form class="list connector-url" onSubmit={addByUrl}>
          <div class="list-row">
            <label class="field">
              <span>Server URL</span>
              <input
                ref={address}
                value={url()}
                onInput={(e) => setUrl(e.currentTarget.value)}
                placeholder="https://mcp.example.com/mcp"
                autocapitalize="off"
                autocorrect="off"
                spellcheck={false}
                required
              />
            </label>
            <label class="field connector-name">
              <span>Name</span>
              <input value={name()} onInput={(e) => setName(e.currentTarget.value)} placeholder="Optional" maxlength={40} />
            </label>
            <button type="submit" class="ghost" disabled={adding() || !url().trim()}>
              Add
            </button>
          </div>
        </form>
        <p class="hint settings-footnote">
          Use a trusted HTTPS address. For Gmail and Slack, connect your own accounts in Settings → Channels.
        </p>
        <div ref={local} tabindex={-1} class="local-servers" role="region" aria-label="Local servers">
          <LocalConnectors agents={props.agents} />
        </div>
      </div>

      <Show when={tokenFor()}>
        {(c) => (
          <Sheet label={`Token for ${c().name}`} onClose={() => setTokenFor(null)}>
            <TokenForm connector={c()} help={entryFor(c())?.tokenHelp ?? null} guide={entryFor(c())?.docs ? entryFor(c())!.id : null} onDone={() => (setTokenFor(null), void load())} />
          </Sheet>
        )}
      </Show>
    </Page>
  );
}

function TokenForm(props: { connector: Connector; help: string | null; guide: string | null; onDone: () => void }) {
  const [token, setToken] = createSignal("");
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const save = async (e: SubmitEvent) => {
    e.preventDefault();
    setSaving(true);
    setError("");
    try {
      await api.connectorSetToken(props.connector.id, token());
      setToken("");
      props.onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };
  return (
    <form class="connector-token" onSubmit={save}>
      <h1>Token for {props.connector.name}</h1>
      <p class="hint">
        {props.help ?? "Paste an access token for this server. Grimoire sends it as a bearer token."} It's saved in your Keychain, and familiars
        never see it.
      </p>
      <label class="field">
        <span>Access token</span>
        <input type="password" value={token()} onInput={(e) => setToken(e.currentTarget.value)} autocomplete="off" required />
      </label>
      <Show when={error()}>
        <p class="error-box" role="alert">
          {error()}
        </p>
      </Show>
      <div class="form-actions">
        <Show when={props.guide}>
          {(guide) => (
            <button type="button" class="ghost" onClick={() => void api.openConnectorGuide(guide()).catch((err) => setError(errorText(err)))}>
              Setup guide
            </button>
          )}
        </Show>
        <span class="spacer" />
        <button type="button" class="ghost" onClick={props.onDone}>
          Cancel
        </button>
        <button type="submit" class="primary" disabled={saving() || !token().trim()}>
          Save token
        </button>
      </div>
    </form>
  );
}
