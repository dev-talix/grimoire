import { createEffect, createSignal, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import AvatarStudio from "./AvatarStudio";
import { Segmented, Toggle } from "./ui";
import { inkFor, randomAvatar, type Avatar } from "./avatar";
import { api, createFetch, errorText, isCli, isCloud, isLocal, isTextOnly, onEvent, onMountAsync, PROVIDER_NAMES, shortPath, type Access, type Agent, type CliProvider, type Coven, type HostCheck, type Peer, type Provider } from "./api";
import { peerOnline, runsOnOptions } from "./linked";
import { LinkIcon } from "./icons";
import { mailbox } from "./mailbox";
import { LinkedToolFields, ToolFields } from "./ToolFields";
import { createLinkedTools, toolChanges, type ToolOptions } from "./toolChoices";
import { effortName, modelCatalog, modelListHint, modelName, preferredProvider, PROVIDERS, switchNotes } from "./models";
import { BudgetField } from "./BudgetControls";
import { formatTokens, parseTokens, type BudgetPeriod } from "./budgets";
import { ExportButton } from "./ImportExport";
import TemplateImport from "./TemplateImport";
import { followUntouched } from "./panel";
import { CheckInsField } from "./CheckInSettings";
import { sameSettings, settingsOf, type CheckInSettings, type CheckInStatus } from "./checkins";

const AGENT_ACCESS_HELP: Record<Access, string> = {
  workspace: "Edits files in its workspace. Asks you before every command.",
  full: "Changes any file and runs commands without asking, unless your Permissions rules say to ask.",
};
const ACCESS_HELP: Record<CliProvider, Record<Access, string>> = {
  codex: {
    workspace: "Runs in the Codex sandbox and changes files only in its workspace.",
    full: "Runs without a sandbox. It can change any file and use the network.",
  },
  claude: AGENT_ACCESS_HELP,
};

function checkSummary(result: HostCheck | string, provider: Provider): string {
  if (typeof result === "string") return result;
  if (!result.reachable) return result.error ?? "Could not connect.";
  const where = (path: string | null) => path ?? "not found";
  const missing = !isCli(provider) || result[provider] ? "" : ` Install ${PROVIDER_NAMES[provider]} on that computer.`;
  return `Connected. Codex: ${where(result.codex)}. Claude: ${where(result.claude)}.${missing}`;
}

export default function AgentForm(props: {
  agent?: Agent;
  covens?: Coven[];
  onSaved: (agent: Agent) => void;
  onCancel?: () => void;
  onDeleted?: (id: string) => void;
  onLinkMac?: () => void;
  /** Offers importing a marketplace template instead; gets the new familiar's id. */
  onImported?: (agentId: string) => void;
}) {
  const editing = !!props.agent;
  const [name, setName] = createSignal(props.agent?.name ?? "");
  const [provider, setProvider] = createSignal<Provider>(props.agent?.provider ?? preferredProvider());
  const [model, setModel] = createSignal(props.agent?.model ?? "");
  const [effort, setEffort] = createSignal(props.agent?.effort ?? "");
  const [coven, setCoven] = createSignal(props.agent?.covenId ?? "");
  const local = () => isTextOnly(provider());
  const cli = () => isCli(provider());
  const cloud = () => isCloud(provider());
  const acp = () => provider() === "acp";
  const switched = () => editing && provider() !== props.agent!.provider;
  const [refresh, setRefresh] = createSignal(0);
  const catalog = createFetch(() => [provider(), refresh()] as const, ([id]) => modelCatalog(id));
  const models = () => catalog() ?? [];
  const chatHint = () => {
    const hint = modelListHint(provider(), catalog(), "refresh");
    if (hint) return hint;
    if (acp()) return model() && !models().some((m) => m.id === model())
      ? "This agent was removed. Choose a saved agent."
      : "The agent receives chat history and memory and uses its default model. Usage may cost money.";
    if (model() && !models().some((m) => m.id === model())) return "The saved model is unavailable. Choose another.";
    if (cloud()) return "OpenCode sends text and memory to this provider. Usage may cost money. No files or tools.";
    if (provider() === "copilot") return "Text and memory only. GitHub may bill additional usage if you enabled it. No files, apps or tools.";
    return "Text and memory only. Local models can't use files, apps or tools.";
  };
  const efforts = () =>
    models().find((m) => m.id === model())?.efforts ??
    models().find((m) => m.isDefault)?.efforts ?? (cli() ? ["low", "medium", "high", "xhigh", "max"] : []);
  const defaultLabel = () => {
    if (peerId()) return "Default on that Mac";
    const fallback = (switched() ? null : props.agent?.activeModel) ?? models().find((m) => m.isDefault)?.id;
    return fallback ? `Default (${modelName(fallback, models())})` : "Default";
  };
  const chooseProvider = (next: Provider) => {
    if (provider() === next) return;
    if (acp() || isTextOnly(next)) setAccess("workspace");
    setProvider(next);
    // Picking the familiar's own provider again brings back what it has.
    const own = props.agent?.provider === next ? props.agent : undefined;
    setModel(own?.model ?? "");
    setEffort(own?.effort ?? "");
    if (own) setAccess(own.access);
  };
  const [workspace, setWorkspace] = createSignal("");
  const [peerId, setPeerId] = createSignal("");
  const [peers, setPeers] = createSignal<Peer[] | null>();
  const peer = () => peers()?.find((p) => p.id === peerId());
  const remoteTools = createLinkedTools(peerId, null, () => peerOnline(peer()));
  const unavailable = () => !!peerId() && !peerOnline(peer());
  const chooseMac = (id: string) => {
    if (id && !cli()) chooseProvider("codex");
    setPeerId(id);
    setError("");
  };
  const macHint = () => {
    const list = peers();
    if (list === undefined) return "Checking linked Macs…";
    if (list === null) return "Couldn't load linked Macs.";
    if (!peerId()) return list.length ? "" : "Open Grimoire on both Macs and connect them to the same Tailscale network.";
    const mac = peer();
    if (!mac || mac.refused) return "That Mac is no longer linked. Link it again or choose another Mac.";
    if (!mac.online) return `${mac.name} is offline. Choose another Mac or wait for it to reconnect.`;
    return `Sign in to ${PROVIDER_NAMES[provider()]} on ${mac.name}. This familiar starts with workspace access.`;
  };
  let version = 0;
  const loadPeers = async () => {
    const request = ++version;
    const status = await api.linkStatus().catch(() => null);
    if (request === version) setPeers(status?.peers ?? null);
  };
  onMountAsync(async (keep) => {
    if (editing) return;
    keep(await onEvent("links_changed", loadPeers));
    await loadPeers();
  });
  const [checking, setChecking] = createSignal(false);
  const [check, setCheck] = createSignal<HostCheck | string | null>(null);
  const checkConnection = async () => {
    if (!props.agent?.host) return;
    setChecking(true);
    setCheck(null);
    try {
      // Reaching the Mac also finishes the setup of familiars waiting on it.
      setCheck(await api.checkHost(props.agent.host));
    } catch (err) {
      setCheck(errorText(err));
    } finally {
      setChecking(false);
    }
  };
  const [access, setAccess] = createSignal<Access>(props.agent?.access ?? "workspace");
  const [avatar, setAvatar] = createSignal<Avatar>(props.agent?.avatar ?? randomAvatar());
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const [confirmDelete, setConfirmDelete] = createSignal(false);
  const [importing, setImporting] = createSignal(false);
  const [budget, setBudget] = createSignal("");
  // Settings sit beside the chat, which can change the model, effort, and access while they're open.
  // A field the user hasn't touched follows those changes, so saving doesn't undo them.
  if (props.agent) {
    let before = props.agent;
    createEffect(
      () => props.agent!,
      (after) => {
        setName((v) => followUntouched(v, before.name, after.name));
        // A model picked in the chat belongs to the provider it's leaving.
        if (untrack(provider) === before.provider) {
          setProvider(after.provider);
          setModel((v) => followUntouched(v, before.model ?? "", after.model ?? ""));
          setEffort((v) => followUntouched(v, before.effort ?? "", after.effort ?? ""));
          setAccess((v) => followUntouched(v, before.access, after.access));
        }
        setCoven((v) => followUntouched(v, before.covenId ?? "", after.covenId ?? ""));
        setAvatar((v) => followUntouched(v, before.avatar, after.avatar));
        before = after;
      },
    );
  }
  const [period, setPeriod] = createSignal<BudgetPeriod>("day");
  let hadBudget = false;
  onSettled(() => {
    const id = props.agent?.id;
    if (!id) return;
    api.listBudgets().then((list) => {
      const saved = list.find((b) => b.agentId === id);
      hadBudget = !!saved;
      if (saved) {
        setBudget(formatTokens(saved.tokens));
        setPeriod(saved.period);
      }
    }, () => undefined);
  });
  const toolsHere = () => !local() && !peerId() && !props.agent?.host;
  let initialTools: ToolOptions = { macApps: [], sources: [], connectors: [], skills: [] };
  const [localTools, setLocalTools] = createSignal(initialTools);
  const received = (group: Partial<ToolOptions>) => {
    initialTools = { ...initialTools, ...group };
    setLocalTools((tools) => ({ ...tools, ...group }));
  };
  onSettled(() => {
    const id = props.agent?.id ?? null;
    api.listConnectors().then((list) => {
      const connectors = list.map((c) => ({ id: c.id, name: c.name, signedIn: !!c.auth, on: !!id && c.agents.includes(id) }));
      received({ connectors });
    }, () => undefined);
    api.skillLibrary().then((list) => {
      const skills = list.map((s) => ({ name: s.name, description: s.description, on: !!id && s.agents.includes(id) }));
      received({ skills });
    }, () => undefined);
    api.agentMacApps(id).then((macApps) => received({ macApps }), () => undefined);
    mailbox.agentTools(id).then((sources) => received({ sources }), () => undefined);
  });
  const [checkins, setCheckins] = createSignal<CheckInSettings | null>(null);
  const [checkinStatus, setCheckinStatus] = createSignal<CheckInStatus | null>(null);
  const loadCheckins = () => {
    const id = props.agent?.id;
    if (id && cli() && toolsHere()) api.getCheckins(id).then(setCheckinStatus, () => undefined);
  };
  onSettled(loadCheckins);
  onMountAsync(async (keep) => keep(await onEvent("checkins_changed", loadCheckins)));
  // The form's copy starts from the saved settings and keeps the person's edits after a reload.
  const checkinValue = () => checkins() ?? (checkinStatus() ? settingsOf(checkinStatus()!) : null);
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  const needsAgent = () => acp() && (!editing || switched() || access() === "full") && (access() !== "full" || !models().some((m) => m.id === model()));

  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    if (saving() || unavailable() || remoteTools.blocked()) return;
    setError("");
    if (needsAgent()) {
      setError("Choose a saved ACP agent and allow full access.");
      return;
    }
    if (local() && !model()) {
      setError(isLocal(provider()) ? "Choose a downloaded model first." : `Choose a ${PROVIDER_NAMES[provider()]} model first.`);
      return;
    }
    const target = peer();
    const tokens = target ? null : parseTokens(budget());
    if (Number.isNaN(tokens)) {
      setError("Write the budget as a number of tokens, like 50000 or 50k, or leave it empty for no limit.");
      return;
    }
    setSaving(true);
    try {
      const details = { name: name(), provider: provider(), model: model(), avatar: avatar(), effort: effort() };
      if (target) {
        props.onSaved(await api.createAgent({ ...details, peerId: target.id, workspace: "", access: "workspace", tools: remoteTools.changes() }));
        return;
      }
      const useLocalTools = toolsHere();
      const tools = localTools();
      const saved = props.agent
        ? await api.updateAgent(props.agent.id, {
            ...details,
            access: access(),
            // The chat beside these settings can switch to a model that doesn't offer the effort picked here.
            effort: efforts().includes(effort()) ? effort() : "",
            covenId: coven() || null,
          }, useLocalTools ? toolChanges(initialTools, tools) : undefined)
        : await api.createAgent({
            ...details,
            workspace: local() && !acp() ? "" : workspace(),
            access: access(),
            covenId: coven() || null,
          });
      if (editing && useLocalTools) initialTools = tools;
      if (tokens !== null || hadBudget) await api.setBudget(saved.id, tokens === null ? null : { tokens, period: period() });
      if (!editing && useLocalTools) {
        // This local familiar already exists. Don't invite a duplicate if a tool needs to be set again.
        if (tools.connectors.length) await api.setAgentConnectors(saved.id, tools.connectors.filter((c) => c.on).map((c) => c.id)).catch(() => undefined);
        if (tools.macApps.length) await api.setAgentMacApps(saved.id, tools.macApps.filter((a) => a.on).map((a) => a.id)).catch(() => undefined);
        if (tools.sources.length) await mailbox.setAgentTools(saved.id, tools.sources).catch(() => undefined);
        const skills = tools.skills.filter((s) => s.on).map((s) => s.name);
        if (skills.length) await api.changeAgentSkills(saved.id, skills, []).catch(() => undefined);
      }
      const edited = checkins();
      const status = checkinStatus();
      if (editing && cli() && edited && status && !sameSettings(edited, settingsOf(status))) {
        setCheckinStatus(await api.saveCheckins(saved.id, edited));
        setCheckins(null);
      }
      props.onSaved(saved);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    const agent = props.agent;
    if (!agent) return;
    if (!confirmDelete()) {
      setConfirmDelete(true);
      confirmTimer = window.setTimeout(() => setConfirmDelete(false), 4000);
      return;
    }
    try {
      await api.deleteAgent(agent.id);
      props.onDeleted?.(agent.id);
    } catch (err) {
      setError(errorText(err));
    }
  };

  const formContent = (
      <form
        class={["agent-form", { editing }]}
        style={{ "--agent": avatar().color, "--agent-ink": inkFor(avatar().color) }}
        onSubmit={submit}
      >
        <Show when={editing}>
          <div class="agent-form-head">
            <h1>Familiar settings</h1>
          </div>
        </Show>
        <AvatarStudio avatar={avatar()} name={name()} onChange={setAvatar} />

        <div class="form-grid">
          <Show when={!editing}>
            <div class="field wide">
              <span>Runs on</span>
              <div class="mac-choices">
                <Segmented label="Runs on" value={peerId()} options={runsOnOptions(peers() ?? [])} onChange={chooseMac} />
                <Show when={props.onLinkMac}>
                  <button type="button" class="ghost small" onClick={props.onLinkMac}>
                    <LinkIcon /> Link a Mac
                  </button>
                </Show>
                <Show when={peers() === null}>
                  <button type="button" class="ghost small" onClick={loadPeers}>Try again</button>
                </Show>
              </div>
              <Show when={macHint()}>{(hint) => <p class="hint" role="status">{hint()}</p>}</Show>
            </div>
          </Show>

          <label class="field">
            <span>Name</span>
            <input value={name()} onInput={(e) => setName(e.currentTarget.value)} placeholder="Site builder" autofocus required maxlength={60} />
          </label>

          <Show when={editing}>
            <div class="field">
              <span>Runs on</span>
              <p class="readonly">
                {props.agent!.host ?? "This Mac"}
                {cloud() ? " via OpenCode" : local() && !acp() ? "" : ` in ${shortPath(props.agent!.workspace)}`}
              </p>
            </div>
            <Show when={props.agent!.host}>
              <div class="field">
                <span>Connection</span>
                <button type="button" class="ghost check-button" disabled={checking()} onClick={checkConnection}>
                  {checking() ? "Checking..." : "Check connection"}
                </button>
              </div>
              <Show when={check()}>
                {(result) => (
                  <p class="hint check-result" role="status">
                    {checkSummary(result(), provider())}
                  </p>
                )}
              </Show>
            </Show>
          </Show>
          <label class="field">
            <span>Provider</span>
            <select value={provider()} onChange={(e) => chooseProvider(e.currentTarget.value as Provider)}>
              <For each={peerId() || props.agent?.host ? PROVIDERS.filter(isCli) : PROVIDERS}>{(id) => <option value={id} selected={id === provider()}>{PROVIDER_NAMES[id]}{id === "acp" ? " (local command)" : isLocal(id) ? " (local)" : isTextOnly(id) ? " (chat only)" : ""}</option>}</For>
            </select>
          </label>

          <label class={["field", { wide: local() }]}>
            <span>{acp() ? "ACP agent" : "Model"}</span>
            <select value={model()} required={local()} disabled={local() && !models().length} onChange={(e) => {
              if (acp()) setAccess("workspace");
              setModel(e.currentTarget.value);
              if (!efforts().includes(effort())) setEffort("");
            }}>
              <option value="" selected={!model()} disabled={local()}>{acp() ? "Choose an agent" : local() ? (catalog() === undefined ? "Checking models…" : isLocal(provider()) ? "Choose a downloaded model" : "Choose a model") : defaultLabel()}</option>
              <For each={models()}>{(option) => <option value={option.id} selected={option.id === model()}>{option.name}{cloud() && option.description ? ` · ${option.id}` : ""}</option>}</For>
              <Show when={model() && !models().some((m) => m.id === model())}>
                <option value={model()} selected>{acp() ? model().split("#")[0] : local() ? model() : modelName(model())}</option>
              </Show>
            </select>
          </label>

          <Show when={!local()}>
            <label class="field">
              <span>Effort</span>
              <select value={effort()} disabled={!efforts().length} onChange={(e) => setEffort(e.currentTarget.value)}>
                <option value="">Default</option>
                <For each={efforts()}>{(level) => <option value={level}>{effortName(level)}</option>}</For>
              </select>
            </label>
          </Show>
          <Show when={local() || (!cli() && !catalog())}>
            <div class="field wide">
              <div class="model-heading">
                <p class="hint" role="status">{chatHint()}</p>
                <button type="button" class="ghost small" disabled={catalog() === undefined} onClick={() => setRefresh((n) => n + 1)}>{acp() ? "Refresh agents" : "Refresh models"}</button>
              </div>
            </div>
          </Show>

          <Show when={switched()}>
            <div class="field wide hint" role="status">
              <span>Switching to {PROVIDER_NAMES[provider()]}</span>
              <For each={switchNotes(props.agent!.provider, provider())}>{(note) => <p>{note}</p>}</For>
              <Show when={props.agent!.host}><p>{PROVIDER_NAMES[provider()]} must be installed and signed in on {props.agent!.host}.</p></Show>
            </div>
          </Show>
          <Show when={props.agent?.host}>
            <p class="hint field wide">Only Codex and Claude run on another computer.</p>
          </Show>

          <Show when={acp()}>
            <div class="field wide">
              <div class="model-heading">
                <span>Allow full access</span>
                <Toggle label="Allow full access" checked={access() === "full"} onChange={(on) => setAccess(on ? "full" : "workspace")} />
              </div>
              <p class="hint">This agent can run commands and change files outside its workspace, even during scheduled turns. Saving with access off stops active turns and blocks new ones.</p>
            </div>
          </Show>

          <Show when={props.covens?.length && !peerId()}>
            <label class="field wide">
              <span>Coven</span>
              <select value={coven()} onChange={(e) => setCoven(e.currentTarget.value)}>
                <option value="">Unbound</option>
                <For each={props.covens}>{(c) => <option value={c.id}>{c.name}</option>}</For>
              </select>
            </label>
          </Show>

          <Show when={!editing && !peerId() && (!local() || acp())}>
            <label class="field wide">
              <span>Workspace folder</span>
              <input
                value={workspace()}
                onInput={(e) => setWorkspace(e.currentTarget.value)}
                placeholder="A new folder in ~/Grimoire"
                autocapitalize="off"
                autocorrect="off"
                spellcheck={false}
              />
            </label>
          </Show>

          <Show when={!peerId()}>
            <BudgetField text={budget()} period={period()} onText={setBudget} onPeriod={setPeriod} />
          </Show>

          <Show when={editing && cli() && checkinValue()}>
            {(value) => <CheckInsField agent={props.agent!} value={value()} status={checkinStatus()} onChange={setCheckins} />}
          </Show>
          <Show when={toolsHere()}>
            <ToolFields value={localTools()} onChange={setLocalTools} saving={saving()} />
          </Show>
          <Show when={peerOnline(peer())}>
            <LinkedToolFields tools={remoteTools} mac={peer()!.name} saving={saving()} onReload={() => setError("")} />
          </Show>
          <Show when={!local() && !peerId()}>
            <div class="field wide">
              <span>Access</span>
              <Segmented
                label="Access"
                value={access()}
                options={[
                  { value: "workspace", label: "Workspace only" },
                  { value: "full", label: "Full access" },
                ]}
                onChange={setAccess}
              />
              <p class="hint">{(cli() ? ACCESS_HELP[provider() as CliProvider] : AGENT_ACCESS_HELP)[access()]}</p>
            </div>
          </Show>
        </div>

        <Show when={error()}>
          <p class="error-box" role="alert">
            {error()}
          </p>
        </Show>

        <div class="form-actions">
          <Show when={editing}>
            <button type="button" class="ghost danger" onClick={remove}>
              {confirmDelete() ? "Click again to delete" : "Delete familiar"}
            </button>
            <ExportButton kind="familiar" id={props.agent!.id} onError={setError} />
          </Show>
          <span class="spacer" />
          <Show when={props.onCancel}>
            <button type="button" class="ghost" onClick={() => props.onCancel?.()}>
              Cancel
            </button>
          </Show>
          <button class="primary" type="submit" disabled={saving() || unavailable() || remoteTools.blocked() || !name().trim() || needsAgent() || (local() && !model())}>
            {editing ? "Save changes" : peer() ? `Summon on ${peer()!.name}` : "Summon familiar"}
          </button>
        </div>
      </form>
  );

  return (
    <>
      <Show
        when={!editing}
        fallback={formContent}
      >
        <section class="page" data-slot="page">
          <header class="page-header" data-tauri-drag-region>
            <h1 data-tauri-drag-region>Summon a familiar</h1>
            <div class="page-actions">
              <Show when={!peerId() && props.onImported}>
                <button type="button" class="ghost small template-entry" onClick={() => setImporting(true)}>
                  Import a Grok Bot template
                </button>
              </Show>
            </div>
          </header>
          <div class="page-body">{formContent}</div>
        </section>
      </Show>
      {/* Outside the form: the sheet's own forms would otherwise submit the Summon form too. */}
      <Show when={importing() && props.onImported}>
        {(onImported) => <TemplateImport onClose={() => setImporting(false)} onCreated={(id) => (setImporting(false), onImported()(id))} />}
      </Show>
    </>
  );
}
