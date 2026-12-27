import { createSignal, For, lazy, Loading, Match, onSettled, Show, Switch } from "solid-js";
import { api, createFetch, errorText, isCli, PROVIDER_NAMES, relativeTime, type AgentProvider, type CliProvider, type CloudProvider, type PlanLimits, type ProviderStatus, type Settings, type SignInProvider } from "./api";
import ProviderLogo from "./ProviderLogo";
import { ChevronIcon, RefreshIcon } from "./icons";
import { AGENT_PROVIDERS, CLOUD_PROVIDERS, DEFAULT_PROVIDER_KEY, forgetModels, preferredProvider, PROVIDERS } from "./models";
import { Page, Segmented } from "./ui";
import { claudeWindows, codexWindows, currentWindows, type LimitWindow } from "./usage";
import { Meter, planName } from "./UsagePage";

export const ProviderSignIn = lazy(() => import("./ProviderSignIn"));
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

type AccountId = CliProvider | AgentProvider | "copilot";
const ACCOUNTS: AccountId[] = ["codex", "claude", ...AGENT_PROVIDERS, "copilot"];

function CopilotDetails(props: { refresh: number }) {
  const catalog = createFetch(() => props.refresh, () => api.listModels("copilot"));
  return (
    <p class="settings-detail">
      {catalog() === undefined ? "Checking models…"
        : catalog() === null ? "Couldn't list Copilot models. Refresh to try again."
        : catalog()?.length ? catalog()?.map((m) => m.name).join(", ")
        : "OpenCode lists no GitHub Copilot models."}
    </p>
  );
}

function Account(props: {
  id: AccountId;
  account?: ProviderStatus;
  limits?: PlanLimits;
  gemini?: LimitWindow[] | null;
  refresh: number;
  billing?: Settings["claudeBilling"];
  busy: boolean;
  changeBilling: (value: Settings["claudeBilling"]) => void;
  signIn: () => void;
}) {
  const id = props.id;
  const name = PROVIDER_NAMES[id];
  const [open, setOpen] = createSignal(false);
  const openCode2 = () => (id === "copilot" || id === "opencode-agent") && props.account?.version?.startsWith("2.");
  const canSignIn = () => props.account?.installed && !props.account?.signedIn && !openCode2();
  const showStatus = () => !canSignIn() || props.account?.signedIn === null;
  const hasDetails = () => !!(props.account?.version || props.account?.detail || id === "claude" && props.billing || id === "copilot");
  const label = () => {
    if (!props.account?.signedIn) return "";
    if (id === "antigravity") return "Gemini";
    if (props.account.method === "API key") return "API key";
    if (id === "codex") {
      const plan = planName((props.limits?.codex?.rateLimits as { planType?: string })?.planType);
      return plan ? `ChatGPT ${plan}` : props.account.method;
    }
    return planName(props.account.plan) ?? props.account.method;
  };
  const metered = () => props.account?.signedIn && (id === "antigravity" || (isCli(id) && props.account.method !== "API key"));
  const windows = () => currentWindows(id === "antigravity" ? props.gemini ?? []
    : id === "codex" ? codexWindows(props.limits?.codex) : claudeWindows(props.limits?.claude?.info));
  const empty = () => {
    if (id === "antigravity") return props.gemini === undefined ? "Checking Gemini limits…" : "Gemini limits unavailable. Refresh to try again.";
    if (!props.limits && props.busy) return "Checking limits…";
    return id === "claude" ? "Limits update after your next Claude reply." : "Plan limits unavailable.";
  };
  return (
    <div class="list-row model-account">
      <div class="account-heading">
        <button type="button" class="account-details" aria-label={id === "claude" ? "Claude details and billing" : `${name} details`}
          aria-describedby={showStatus() ? `account-${id}-status` : undefined} disabled={!hasDetails()} aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
          <ProviderLogo provider={id} />
          <span class="list-title">{name}</span>
          <Show when={label()}>{(text) => <span class="list-sub">{text()}</span>}</Show>
          <Show when={showStatus()} fallback={<span class="spacer" />}>
            <span class="account-status" role="status" id={`account-${id}-status`}>
              <span class="status-dot" data-state={accountState(props.account)} aria-hidden="true" />
              {props.account?.signedIn ? "Signed in" : accountSummary(props.account)}
            </span>
          </Show>
          <Show when={hasDetails()}><ChevronIcon /></Show>
        </button>
        <Show when={canSignIn()}>
          <button type="button" class="ghost small" aria-label={`Sign in to ${name}`} disabled={props.busy} onClick={props.signIn}>Sign in</button>
        </Show>
      </div>
      <Show when={openCode2() && id === "opencode-agent" && !props.account?.signedIn}>
        <p class="hint">Use <code>/connect</code> in OpenCode 2, then refresh.</p>
      </Show>
      <Show when={metered()}>
        <div class="account-limits">
          <For each={windows()} fallback={<p class="hint">{empty()}</p>}>{(window) => <Meter window={window} />}</For>
        </div>
      </Show>
      <Show when={open() && hasDetails()}>
        <div class="account-extra">
          <Show when={props.account?.version}>{(version) => <p class="hint">{id === "copilot" ? "OpenCode" : name} {version()}</p>}</Show>
          <Show when={props.account?.detail}>{(detail) => <p class="settings-detail"><WithCode text={detail()} /></p>}</Show>
          <Show when={id === "claude" && props.billing}>
            <Show when={metered() && props.limits?.claude}>{(last) => <p class="settings-detail">Last reported {relativeTime(last().at)}</p>}</Show>
            <div class="model-billing">
              <span>Claude billing</span>
              <Segmented label="Pay for Claude with" value={props.billing!} options={[
                { value: "subscription", label: "Subscription", disabled: props.busy },
                { value: "api", label: "API key", disabled: props.busy },
              ]} onChange={props.changeBilling} />
            </div>
            <p class="settings-detail">
              {props.billing === "api" ? "Claude can use your environment's API key. API usage is billed separately." : "Grimoire hides Anthropic API keys from Claude Code."}
              {" "}Changes restart idle Claude sessions.
            </p>
          </Show>
          <Show when={id === "copilot"}>
            <Show when={props.account?.signedIn}><CopilotDetails refresh={props.refresh} /></Show>
            <p class="settings-detail">Text chat through OpenCode, with tools off. GitHub may charge for usage beyond your plan. Grimoire can't check your remaining allowance.</p>
          </Show>
        </div>
      </Show>
    </div>
  );
}

function CloudAccounts(props: { account?: ProviderStatus; busy: boolean; refresh: number; onConnect: (id: CloudProvider) => void }) {
  const unsupported = () => props.account?.version?.startsWith("2.");
  const counts = createFetch(() => props.refresh, api.opencodeModelCounts);
  const [query, setQuery] = createSignal("");
  const shown = () => CLOUD_PROVIDERS.filter((id) => `${id} ${PROVIDER_NAMES[id]}`.toLowerCase().includes(query().toLowerCase().trim()));
  return (
    <>
      <h2 class="section-title">Chat providers via OpenCode</h2>
      <p class="hint">
        {!props.account || counts() === undefined ? "Checking OpenCode…"
          : !props.account.installed ? "Install OpenCode from opencode.ai, then refresh."
          : unsupported() ? "Connecting chat providers here requires OpenCode 1."
          : "Zen offers some free models without sign-in."}
        {" "}Providers receive chat history and memory. Usage may cost money. No files or tools.
      </p>
      <Show when={counts() === null && props.account?.installed && !unsupported()}>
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
                <button type="button" class="ghost small" disabled={props.busy || !props.account?.installed || unsupported()} aria-label={`Connect ${PROVIDER_NAMES[id]}`} onClick={() => props.onConnect(id)}>Connect</button>
              </div>
            );
          }}
        </For>
      </div>
    </>
  );
}

export default function ModelsPage() {
  const [section, setSection] = createSignal<"accounts" | "cloud" | "local" | "acp">("accounts");
  const [signIn, setSignIn] = createSignal<SignInProvider>();
  const [connected, setConnected] = createSignal<SignInProvider>();
  const [refresh, setRefresh] = createSignal(0);
  const [statuses, setStatuses] = createSignal<ProviderStatus[]>();
  const [limits, setLimits] = createSignal<PlanLimits>();
  const [billing, setBilling] = createSignal<Settings["claudeBilling"]>();
  const [preferred, setPreferred] = createSignal(preferredProvider());
  const [checking, setChecking] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const status = (provider: AccountId) => statuses()?.find((s) => s.provider === provider);

  const rank = (id: AccountId) => status(id)?.signedIn ? 0 : status(id)?.installed ? 1 : 2;
  const accounts = () => !statuses() && error() ? [] : [...ACCOUNTS].sort((a, b) => rank(a) - rank(b));
  const gemini = createFetch(() => status("antigravity"), (account) => account?.signedIn ? api.geminiLimits() : Promise.resolve(null));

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

  const refreshAll = () => {
    setRefresh((n) => n + 1);
    void check();
  };
  const busy = () => checking() || saving();
  const refreshButton = (
    <button type="button" class="ghost small" disabled={busy()} onClick={refreshAll}>
      <RefreshIcon /> {checking() ? "Checking…" : "Refresh"}
    </button>
  );
  return (
    <>
      <Page title="Models & plans" actions={refreshButton}>
        <div class="settings model-settings">
          <div class="model-heading model-toolbar">
            <Segmented label="Model providers" value={section()} options={[
              { value: "accounts", label: "Accounts" },
              { value: "cloud", label: "Cloud chat" },
              { value: "local", label: "Local" },
              { value: "acp", label: "ACP" },
            ]} onChange={setSection} />
            <label class="model-default">
              Default for new familiars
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
          <Show when={error()}><p class="error-box settings-error" role="alert">{error()}</p></Show>
          <Show when={connected() && section() === "cloud"}>
            <p class="settings-detail" role="status">OpenCode saved your {PROVIDER_NAMES[connected()!]} credentials.</p>
          </Show>
          <Switch>
            <Match when={section() === "accounts"}>
              <div class="list">
                <For each={accounts()}>{(id) => (
                  <Account id={id} account={status(id)} limits={limits()} gemini={gemini()} refresh={refresh()}
                    billing={billing()} busy={busy()} changeBilling={changeBilling} signIn={() => setSignIn(id)} />
                )}</For>
              </div>
            </Match>
            <Match when={section() === "cloud"}>
              <CloudAccounts account={status("opencode-agent")} busy={busy()} refresh={refresh()} onConnect={(id) => { setConnected(undefined); setSignIn(id); }} />
            </Match>
            <Match when={section() === "local"}>
              <div class="list">
                <LocalModels provider="ollama" refresh={refresh()} />
                <LocalModels provider="lmstudio" refresh={refresh()} />
              </div>
              <p class="hint settings-footnote">Local chat uses text and memory. It needs no subscription and has no access to files or tools.</p>
            </Match>
            <Match when={section() === "acp"}>
              <Loading fallback={<p class="hint">Loading ACP settings…</p>}>
                <AcpRegistry refresh={refresh()} />
              </Loading>
            </Match>
          </Switch>
        </div>
      </Page>
      <Show when={signIn()} keyed>{(provider) => (
        <Loading fallback={<p role="status">Opening sign-in…</p>}>
          <ProviderSignIn provider={provider} onClose={() => setSignIn(undefined)} onSuccess={() => {
            if (section() === "cloud") setConnected(provider);
            refreshAll();
          }} />
        </Loading>
      )}</Show>
    </>
  );
}
