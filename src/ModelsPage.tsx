import { createSignal, For, lazy, Loading, onSettled, Show } from "solid-js";
import { api, createFetch, errorText, isCli, PROVIDER_NAMES, relativeTime, type AgentProvider, type CliProvider, type CloudProvider, type PlanLimits, type ProviderStatus, type Settings } from "./api";
import ProviderLogo from "./ProviderLogo";
import { RefreshIcon } from "./icons";
import { AGENT_PROVIDERS, CLOUD_PROVIDERS, DEFAULT_PROVIDER_KEY, forgetModels, preferredProvider, PROVIDERS } from "./models";
import { Page, Segmented } from "./ui";
import { claudeWindows, codexWindows } from "./usage";
import { Meter, planName } from "./UsagePage";

const AcpRegistry = lazy(() => import("./AcpRegistry"));

export function accountState(status: ProviderStatus | undefined): "loading" | "ok" | "unknown" | "idle" | "off" {
  if (!status) return "loading";
  if (!status.installed || status.signedIn === false) return "idle";
  return status.signedIn ? "ok" : "unknown";
}

export function accountSummary(status: ProviderStatus | undefined): string {
  if (!status) return "Checking…";
  if (!status.installed) return "Not installed";
  if (status.signedIn === false) return "Not signed in";
  if (status.signedIn) return status.method ? `Signed in with ${status.method}` : "Signed in";
  return "Sign-in status unknown";
}

// Renders `backticked` spans as inline code.
export function WithCode(props: { text: string }) {
  return <For each={props.text.split("`")}>{(part, i) => <>{i() % 2 ? <code>{part}</code> : part}</>}</For>;
}

function LocalModels(props: { provider: "ollama" | "lmstudio"; refresh: number }) {
  const catalog = createFetch(() => props.refresh, () => api.listModels(props.provider));
  const name = PROVIDER_NAMES[props.provider];
  const port = props.provider === "ollama" ? 11434 : 1234;
  const state = () => catalog() === undefined ? "Checking…" : catalog() === null ? "Unavailable" : catalog()?.length ? "Ready" : "No models";
  return (
    <div class="list-row settings-row">
      <span class="status-dot" data-state={catalog() === undefined ? "loading" : catalog() === null ? "off" : catalog()?.length ? "ok" : "idle"} aria-hidden="true" />
      <ProviderLogo provider={props.provider} />
      <div class="list-main">
        <div class="model-heading">
          <span class="list-title">{name}</span>
          <span class="settings-value model-state" role="status">{state()}</span>
        </div>
        <Show when={catalog() !== undefined}>
          <p class="settings-detail">
            {catalog() === null
              ? `Check that the ${name} server is running on port ${port}, then refresh.`
              : catalog()?.length
                ? catalog()?.map((m) => m.name).join(", ")
                : `Download a chat model in ${name}, then refresh.`}
          </p>
        </Show>
      </div>
    </div>
  );
}

function AgentAccount(props: { provider: AgentProvider; account: ProviderStatus | undefined; onSignIn: () => void }) {
  return (
    <div class="list-row settings-row">
      <span class="status-dot" data-state={accountState(props.account)} aria-hidden="true" />
      <ProviderLogo provider={props.provider} />
      <div class="list-main">
        <div class="model-heading">
          <span class="list-title">{PROVIDER_NAMES[props.provider]}</span>
          <Show when={props.account?.version}>{(v) => <span class="settings-value">{v()}</span>}</Show>
        </div>
        <p class="settings-detail" role="status">{accountSummary(props.account)}</p>
        <Show when={props.account?.detail}>
          {(detail) => <p class="settings-detail"><WithCode text={detail()} /></p>}
        </Show>
      </div>
      <Show when={props.account?.installed && !props.account?.signedIn}>
        <button type="button" class="ghost small" onClick={() => props.onSignIn()}>Sign in</button>
      </Show>
    </div>
  );
}

// GitHub Copilot through OpenCode: text chat on the person's Copilot plan, never an API key.
function CopilotAccount(props: { account: ProviderStatus | undefined; refresh: number; onSignIn: () => void }) {
  const ready = () => props.account?.signedIn === true;
  const catalog = createFetch(() => [props.refresh, ready()] as const, ([, signedIn]) => (signedIn ? api.listModels("copilot") : Promise.resolve([])));
  const summary = () => (ready() ? "Signed in with GitHub through OpenCode" : accountSummary(props.account));
  return (
    <div class="list-row settings-row">
      <span class="status-dot" data-state={accountState(props.account)} aria-hidden="true" />
      <ProviderLogo provider="copilot" />
      <div class="list-main">
        <div class="model-heading">
          <span class="list-title">{PROVIDER_NAMES.copilot}</span>
          <Show when={props.account?.version}>{(v) => <span class="settings-value">OpenCode {v()}</span>}</Show>
        </div>
        <p class="settings-detail" role="status">{summary()}</p>
        <Show when={props.account?.detail}>
          {(detail) => <p class="settings-detail"><WithCode text={detail()} /></p>}
        </Show>
        <Show when={ready()}>
          <p class="settings-detail">
            {catalog() === undefined ? "Checking models…"
              : catalog() === null ? "Couldn't list Copilot models. Refresh to try again."
              : catalog()?.length ? catalog()?.map((m) => m.name).join(", ")
              : "OpenCode lists no GitHub Copilot models."}
          </p>
        </Show>
        <p class="settings-detail">
          Text chat through OpenCode, with tools off. Usage counts against your GitHub Copilot plan.
          If your account allows paid usage beyond the plan, GitHub may charge for it. Grimoire can’t check your remaining allowance.
        </p>
      </div>
      <Show when={props.account?.installed && !props.account?.signedIn}>
        <button type="button" class="ghost small" onClick={() => props.onSignIn()}>Sign in</button>
      </Show>
    </div>
  );
}

function CloudAccounts(props: { installed?: boolean; refresh: number; onConnect: (id: CloudProvider) => void }) {
  const counts = createFetch(() => props.refresh, api.opencodeModelCounts);
  const [query, setQuery] = createSignal("");
  const shown = () => CLOUD_PROVIDERS.filter((id) => `${id} ${PROVIDER_NAMES[id]}`.toLowerCase().includes(query().toLowerCase().trim()));
  return (
    <>
      <h2 class="section-title">Chat providers via OpenCode</h2>
      <p class="hint">
        {props.installed === undefined || counts() === undefined ? "Checking OpenCode…"
          : props.installed === false ? "Install OpenCode from opencode.ai, then refresh."
          : "Connect in Terminal, then refresh. Zen offers some free models without sign-in."}
        {" "}Providers receive chat history and memory. Usage may cost money. No files or tools.
      </p>
      <Show when={counts() === null && props.installed}>
        <p class="settings-detail" role="alert">Couldn't list models. Check OpenCode and refresh.</p>
      </Show>
      <input class="connector-search" type="search" placeholder="Search providers" aria-label="Search providers" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      <div class="list cloud-providers">
        <For each={shown()} fallback={<p class="list-row hint">No matching providers.</p>}>
          {(id) => {
            const count = () => counts()?.[id] ?? 0;
            return (
              <div class="list-row">
                <ProviderLogo provider={id} />
                <div class="list-main">
                  <span class="list-title">{PROVIDER_NAMES[id]}</span>
                  <Show when={count()}><span class="list-sub">{count()} {count() === 1 ? "model" : "models"}</span></Show>
                </div>
                <button type="button" class="ghost small" disabled={!props.installed} aria-label={`Connect ${PROVIDER_NAMES[id]}`} onClick={() => props.onConnect(id)}>Connect</button>
              </div>
            );
          }}
        </For>
      </div>
    </>
  );
}

export default function ModelsPage() {
  const [refresh, setRefresh] = createSignal(0);
  const [statuses, setStatuses] = createSignal<ProviderStatus[]>();
  const [limits, setLimits] = createSignal<PlanLimits>();
  const [billing, setBilling] = createSignal<Settings["claudeBilling"]>();
  const [preferred, setPreferred] = createSignal(preferredProvider());
  const [checking, setChecking] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const status = (provider: CliProvider | AgentProvider | "copilot") => statuses()?.find((s) => s.provider === provider);

  const check = async () => {
    if (checking()) return;
    setChecking(true);
    setError("");
    forgetModels();
    try {
      const [accounts, settings] = await Promise.all([api.providerStatus(), api.getSettings()]);
      setStatuses(accounts);
      setBilling(settings.claudeBilling);
      setLimits(undefined);
      if (accounts.some((s) => isCli(s.provider) && s.signedIn && s.method !== "API key")) setLimits(await api.planLimits());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setChecking(false);
    }
  };
  onSettled(() => void check());

  const changeBilling = async (next: Settings["claudeBilling"]) => {
    if (checking() || saving() || next === billing()) return;
    setSaving(true);
    setError("");
    try {
      const settings = await api.saveSettings({ ...(await api.getSettings()), claudeBilling: next });
      setBilling(settings.claudeBilling);
      await check();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const refreshButton = (
    <button type="button" class="ghost small" disabled={checking() || saving()} onClick={() => {
      setRefresh((n) => n + 1);
      void check();
    }}>
      <RefreshIcon /> {checking() ? "Checking…" : "Refresh"}
    </button>
  );
  return (
    <Page title="Models & plans" actions={refreshButton}>
      <div class="settings model-settings">
        <Show when={error()}><p class="error-box settings-error" role="alert">{error()}</p></Show>
        <h2 class="section-title">Accounts on this Mac</h2>
        <div class="list">
          <For each={["codex", "claude"] as const}>
            {(provider) => {
              const account = () => status(provider);
              const codex = provider === "codex";
              const windows = () => codex ? codexWindows(limits()?.codex) : claudeWindows(limits()?.claude?.info);
              const plan = () => codex ? planName((limits()?.codex?.rateLimits as { planType?: string })?.planType) : planName(account()?.plan);
              const subscription = () => account()?.signedIn && account()?.method !== "API key";
              return (
                <div class="list-row settings-row">
                  <span class="status-dot" data-state={accountState(account())} aria-hidden="true" />
                  <ProviderLogo provider={provider} />
                  <div class="list-main">
                    <div class="model-heading">
                      <span class="list-title">{PROVIDER_NAMES[provider]}</span>
                      <Show when={account()?.version}>{(v) => <span class="settings-value">{v()}</span>}</Show>
                    </div>
                    <p class="settings-detail" role="status">
                      <Show when={subscription() && plan()} fallback={accountSummary(account())}>
                        {(p) => <>Signed in with a {codex ? "ChatGPT" : "Claude"} {p()}</>}
                      </Show>
                    </p>
                    <Show when={account()?.detail}>
                      {(detail) => <p class="settings-detail"><WithCode text={detail()} /></p>}
                    </Show>
                    <Show when={subscription() && limits()}>
                      <For each={windows()}>{(window) => <Meter window={window} />}</For>
                      <Show when={!windows().length}>
                        <p class="settings-detail">{codex ? "Plan limits unavailable." : "Limits appear after a Claude reply."}</p>
                      </Show>
                      <Show when={!codex && limits()?.claude}>{(last) => <p class="settings-detail">Last reported {relativeTime(last().at)}</p>}</Show>
                    </Show>
                    <Show when={!codex && billing()}>
                      <div class="model-billing">
                        <span>Claude billing</span>
                        <Segmented
                          label="Pay for Claude with"
                          value={billing()!}
                          options={[
                            { value: "subscription", label: "Subscription", disabled: saving() || checking() },
                            { value: "api", label: "API key", disabled: saving() || checking() },
                          ]}
                          onChange={changeBilling}
                        />
                      </div>
                      <p class="settings-detail">
                        {billing() === "api" ? "Claude can use your environment's API key. API usage is billed separately." : "Grimoire hides Anthropic API keys from Claude Code."}
                        {" "}Changes restart idle Claude sessions.
                      </p>
                    </Show>
                  </div>
                  <Show when={account()?.installed && !account()?.signedIn}>
                    <button type="button" class="ghost small" onClick={() => api.openSignIn(provider).catch((e) => setError(errorText(e)))}>Sign in</button>
                  </Show>
                </div>
              );
            }}
          </For>
          <For each={AGENT_PROVIDERS}>
            {(id) => <AgentAccount provider={id} account={status(id)} onSignIn={() => api.openSignIn(id).catch((e) => setError(errorText(e)))} />}
          </For>
          <CopilotAccount account={status("copilot")} refresh={refresh()} onSignIn={() => api.openSignIn("copilot").catch((e) => setError(errorText(e)))} />
        </div>
        <CloudAccounts installed={status("copilot")?.installed} refresh={refresh()} onConnect={(id) => api.openSignIn(id).catch((e) => setError(errorText(e)))} />
        <Loading fallback={<p class="hint">Loading ACP settings…</p>}>
          <AcpRegistry refresh={refresh()} />
        </Loading>
        <h2 class="section-title">Local models</h2>
        <div class="list">
          <LocalModels provider="ollama" refresh={refresh()} />
          <LocalModels provider="lmstudio" refresh={refresh()} />
        </div>
        <p class="hint settings-footnote">Local chat uses text and memory. It needs no subscription and has no access to files or tools.</p>
        <h2 class="section-title">New familiars</h2>
        <div class="list">
          <label class="list-row model-default">
            <span class="list-main">Default provider</span>
            <select value={preferred()} onChange={(e) => {
              const next = PROVIDERS.find((id) => id === e.currentTarget.value);
              if (!next) return;
              try {
                localStorage.setItem(DEFAULT_PROVIDER_KEY, next);
                setPreferred(next);
              } catch {
                e.currentTarget.value = preferred();
                setError("Couldn't save the default provider on this Mac.");
              }
            }}>
              <For each={PROVIDERS}>{(id) => <option value={id}>{PROVIDER_NAMES[id]}</option>}</For>
            </select>
          </label>
        </div>
        <p class="hint settings-footnote">Existing familiars keep their provider. If a limit is reached or a model is missing, the task pauses until you retry.</p>
      </div>
    </Page>
  );
}
