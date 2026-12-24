import { createEffect, createSignal, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import AvatarStudio from "./AvatarStudio";
import { Segmented, Toggle } from "./ui";
import { inkFor, randomAvatar, type Avatar } from "./avatar";
import { api, createFetch, errorText, isCli, isCloud, isLocal, isTextOnly, onEvent, onMountAsync, PROVIDER_NAMES, shortPath, type Access, type Agent, type CliProvider, type Coven, type HostCheck, type MacApp, type Peer, type Provider } from "./api";
import { runsOnOptions } from "./linked";
import { familiarSourceLine, mailbox, type FamiliarSource } from "./mailbox";
import { effortName, modelCatalog, modelListHint, modelName, preferredProvider, PROVIDERS, switchNotes } from "./models";
import { BudgetField } from "./BudgetControls";
import { formatTokens, parseTokens, type BudgetPeriod } from "./budgets";
import { ExportButton } from "./ImportExport";
import TemplateImport from "./TemplateImport";
import { followUntouched } from "./panel";
import { toggleId, type Connector } from "./connectors";
import { skillChanges, type Skill } from "./skills";
import "./connectors.css";
import { CheckInsField } from "./CheckInSettings";
import { sameSettings, settingsOf, type CheckInSettings, type CheckInStatus } from "./checkins";

const ACCESS_HELP: Record<CliProvider, Record<Access, string>> = {
  codex: {
    workspace: "Runs in the Codex sandbox and changes files only in its workspace.",
    full: "Runs without a sandbox. It can change any file and use the network.",
  },
  claude: {
    workspace: "Edits files in its workspace. Shell commands are refused.",
    full: "Runs any command without asking.",
  },
};
const AGENT_ACCESS_HELP: Record<Access, string> = {
  workspace: "Edits files in its workspace. Asks you before every command.",
  full: "Changes any file and runs commands without asking, unless your Permissions rules say to ask.",
};

function checkSummary(result: HostCheck | string, provider: Provider): string {
  if (typeof result === "string") return result;
  if (!result.reachable) return result.error ?? "Could not connect.";
  const where = (path: string | null) => path ?? "not found";
  const missing = !isCli(provider) || result[provider] ? "" : ` Install ${PROVIDER_NAMES[provider]} on that computer before you summon this familiar.`;
  return `Connected. Codex: ${where(result.codex)}. Claude: ${where(result.claude)}.${missing}`;
}

export default function AgentForm(props: {
  agent?: Agent;
  covens?: Coven[];
  onSaved: (agent: Agent) => void;
  onCancel?: () => void;
  onDeleted?: (id: string) => void;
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
    const fallback = (switched() ? null : props.agent?.activeModel) ?? models().find((m) => m.isDefault)?.id;
    return fallback ? `Default (${modelName(fallback, models())})` : "Default";
  };
  const chooseProvider = (next: Provider) => {
    if (provider() === next) return;
    if (!isCli(next)) setRunsOn("here");
    if (acp() || isTextOnly(next)) setAccess("workspace");
    setProvider(next);
    // Picking the familiar's own provider again brings back what it has.
    const own = props.agent?.provider === next ? props.agent : undefined;
    setModel(own?.model ?? "");
    setEffort(own?.effort ?? "");
    if (own) setAccess(own.access);
  };
  const [workspace, setWorkspace] = createSignal("");
  // "here", "ssh", or "peer:<id>" for a linked Mac.
  const [runsOn, setRunsOn] = createSignal("here");
  const remote = () => runsOn() === "ssh";
  const [peers, setPeers] = createSignal<Peer[]>([]);
  const peer = () => (runsOn().startsWith("peer:") ? peers().find((p) => `peer:${p.id}` === runsOn()) : undefined);
  const linkedMac = () => runsOn().startsWith("peer:");
  onMountAsync(async (keep) => {
    if (editing) return;
    const load = () => api.linkStatus().then((s) => setPeers(s.peers), () => setPeers([]));
    keep(await onEvent("links_changed", () => void load()));
    await load();
  });
  const [host, setHost] = createSignal(props.agent?.host ?? "");
  const [checking, setChecking] = createSignal(false);
  const [check, setCheck] = createSignal<HostCheck | string | null>(null);
  // A familiar saved while its Mac was offline, shown here before the form closes.
  const [savedPending, setSavedPending] = createSignal<Agent | null>(null);
  const checkConnection = async () => {
    setChecking(true);
    setCheck(null);
    try {
      // Reaching the Mac also finishes the setup of familiars waiting on it.
      setCheck(await api.checkHost(host()));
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
  const [connectors, setConnectors] = createSignal<Connector[]>([]);
  const [enabled, setEnabled] = createSignal<string[]>([]);
  onSettled(() => {
    api.listConnectors().then((list) => {
      setConnectors(list);
      const id = props.agent?.id;
      if (id) setEnabled(list.filter((c) => c.agents.includes(id)).map((c) => c.id));
    }, () => undefined);
  });
  const [checkins, setCheckins] = createSignal<CheckInSettings | null>(null);
  const [checkinStatus, setCheckinStatus] = createSignal<CheckInStatus | null>(null);
  const loadCheckins = () => {
    const id = props.agent?.id;
    if (id && cli() && connectorsHere()) api.getCheckins(id).then(setCheckinStatus, () => undefined);
  };
  onSettled(loadCheckins);
  onMountAsync(async (keep) => keep(await onEvent("checkins_changed", loadCheckins)));
  // The form's copy starts from the saved settings and keeps the person's edits after a reload.
  const checkinValue = () => checkins() ?? (checkinStatus() ? settingsOf(checkinStatus()!) : null);
  const [skills, setSkills] = createSignal<Skill[]>([]);
  const [skillsOn, setSkillsOn] = createSignal<string[]>([]);
  // What was on when the form opened, so saving sends only the switches the person flipped.
  let skillsAtOpen: string[] = [];
  onSettled(() => {
    api.skillLibrary().then((list) => {
      setSkills(list);
      const id = props.agent?.id;
      if (id) setSkillsOn((skillsAtOpen = list.filter((s) => s.agents.includes(id)).map((s) => s.name)));
    }, () => undefined);
  });
  // Connectors go through the tool socket on this Mac, so familiars elsewhere can't use them yet.
  const connectorsHere = () => !local() && !linkedMac() && !remote() && !props.agent?.host && !props.agent?.home;
  // Mac apps run on this Mac too, and start off for every familiar.
  const [macApps, setMacApps] = createSignal<MacApp[]>([]);
  onSettled(() => {
    api.agentMacApps(props.agent?.id ?? null).then(setMacApps, () => undefined);
  });
  // Gmail and Slack read tools use the sign-ins from Settings > Channels, and start off for every familiar.
  const [mailSources, setMailSources] = createSignal<FamiliarSource[]>([]);
  onSettled(() => {
    mailbox.agentTools(props.agent?.id ?? null).then(setMailSources, () => undefined);
  });
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  const needsAgent = () => acp() && (!editing || switched() || access() === "full") && (access() !== "full" || !models().some((m) => m.id === model()));

  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    setError("");
    if (needsAgent()) {
      setError("Choose a saved ACP agent and allow full access.");
      return;
    }
    if (local() && !model()) {
      setError(isLocal(provider()) ? "Choose a downloaded model first." : `Choose a ${PROVIDER_NAMES[provider()]} model first.`);
      return;
    }
    const tokens = parseTokens(budget());
    if (Number.isNaN(tokens)) {
      setError("Write the budget as a number of tokens, like 50000 or 50k, or leave it empty for no limit.");
      return;
    }
    if (!editing && remote() && !host().trim()) {
      setError("Write the other computer's SSH destination, like me@studio.local or pi@raspberrypi.local.");
      return;
    }
    const target = peer();
    if (!editing && linkedMac() && !target?.online) {
      setError(`${target?.name ?? "That Mac"} is offline. Pick another Mac, or try again when it's back.`);
      return;
    }
    setSaving(true);
    try {
      const saved = props.agent
        ? await api.updateAgent(props.agent.id, {
            name: name(),
            provider: provider(),
            model: model(),
            access: access(),
            avatar: avatar(),
            // The chat beside these settings can switch to a model that doesn't offer the effort picked here.
            effort: efforts().includes(effort()) ? effort() : "",
            covenId: coven() || null,
          })
        : await api.createAgent(
            target
              ? { name: name(), provider: provider(), model: model(), workspace: "", access: access(), avatar: avatar(), effort: effort(), peerId: target.id }
              : {
                  name: name(),
                  provider: provider(),
                  model: model(),
                  workspace: local() && !acp() ? "" : workspace(),
                  access: access(),
                  avatar: avatar(),
                  effort: effort(),
                  covenId: coven() || null,
                  host: remote() ? host() : "",
                },
          );
      // A linked Mac keeps its familiars' budgets; this Mac can't set one there.
      if (!target && (tokens !== null || hadBudget)) await api.setBudget(saved.id, tokens === null ? null : { tokens, period: period() });
      if (connectorsHere() && connectors().length > 0) {
        const assigned = api.setAgentConnectors(saved.id, enabled());
        // A new familiar exists by now; failing here would invite a second Summon and a duplicate.
        // Its connectors can be turned on again in its settings.
        await (editing ? assigned : assigned.catch(() => undefined));
      }
      const edited = checkins();
      const status = checkinStatus();
      if (editing && cli() && edited && status && !sameSettings(edited, settingsOf(status))) {
        setCheckinStatus(await api.saveCheckins(saved.id, edited));
        setCheckins(null);
      }
      if (connectorsHere() && macApps().length > 0) {
        const apps = api.setAgentMacApps(saved.id, macApps().filter((a) => a.on).map((a) => a.id));
        await (editing ? apps : apps.catch(() => undefined));
      }
      if (connectorsHere() && mailSources().length > 0) {
        const sources = mailbox.setAgentTools(saved.id, mailSources());
        await (editing ? sources : sources.catch(() => undefined));
      }
      // Skill folders live on this Mac too. A familiar can save a skill while this form is open, so
      // only the flipped switches go back, and the rest stay as they are now.
      const changed = skillChanges(skillsAtOpen, skillsOn());
      if (connectorsHere() && (changed.on.length || changed.off.length)) {
        const assigned = api.changeAgentSkills(saved.id, changed.on, changed.off);
        await (editing ? assigned : assigned.catch(() => undefined));
      }
      if (!editing && saved.setupPending) {
        setSavedPending(saved);
        return;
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
              <For each={props.agent?.host ? PROVIDERS.filter(isCli) : PROVIDERS}>{(id) => <option value={id} selected={id === provider()}>{PROVIDER_NAMES[id]}{id === "acp" ? " (local command)" : isLocal(id) ? " (local)" : isTextOnly(id) ? " (chat only)" : ""}</option>}</For>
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

          <Show when={props.covens?.length && !linkedMac()}>
            <label class="field wide">
              <span>Coven</span>
              <select value={coven()} onChange={(e) => setCoven(e.currentTarget.value)}>
                <option value="">Unbound</option>
                <For each={props.covens}>{(c) => <option value={c.id}>{c.name}</option>}</For>
              </select>
            </label>
          </Show>

          <Show when={!editing && cli()}>
            <div class="field wide">
              <span>Runs on</span>
              <Segmented label="Runs on" value={runsOn()} options={runsOnOptions(peers())} onChange={setRunsOn} />
              <Show when={peer()}>
                {(mac) => (
                  <p class="hint">
                    It lives on {mac().name} and shows up here too. Only {mac().name} can change it, any linked Mac can delete it, and{" "}
                    {PROVIDER_NAMES[provider()]} must be installed and signed in there.
                  </p>
                )}
              </Show>
              <Show when={remote()}>
                <p class="hint">
                  Use a Mac or a Linux computer, like a Raspberry Pi on 64-bit Raspberry Pi OS. SSH must sign in with a key, without a password
                  prompt, and {PROVIDER_NAMES[provider()]} must be installed and signed in on that computer. This Mac still runs Grimoire and
                  sends the turns. Familiars there run without Grimoire's tools and can't take attachments yet.
                </p>
              </Show>
            </div>
            <Show when={remote()}>
              <label class="field">
                <span>SSH destination</span>
                <input
                  value={host()}
                  onInput={(e) => {
                    setHost(e.currentTarget.value);
                    setCheck(null);
                  }}
                  placeholder="me@studio.local"
                  autocapitalize="off"
                  autocorrect="off"
                  spellcheck={false}
                  required
                />
              </label>
              <div class="field">
                <span>Connection</span>
                <button type="button" class="ghost check-button" disabled={checking() || !host().trim()} onClick={checkConnection}>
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

          <Show when={!editing && !linkedMac() && (!local() || acp())}>
            <label class="field wide">
              <span>{remote() ? "Workspace on that computer" : "Workspace folder"}</span>
              <input
                value={workspace()}
                onInput={(e) => setWorkspace(e.currentTarget.value)}
                placeholder={remote() ? "A new folder in ~/Grimoire there" : "A new folder in ~/Grimoire"}
                autocapitalize="off"
                autocorrect="off"
                spellcheck={false}
              />
            </label>
          </Show>

          <Show when={!linkedMac()}>
            <BudgetField text={budget()} period={period()} onText={setBudget} onPeriod={setPeriod} />
          </Show>

          <Show when={connectorsHere()}>
            <div class="field wide">
              <span>Connectors</span>
              <Show when={connectors().length > 0} fallback={<p class="hint">Add hosted servers like Linear or Notion in Settings, under Connectors, then turn them on here.</p>}>
                <div class="list connector-toggles">
                  <For each={connectors()}>
                    {(c) => (
                      <div class="list-row">
                        <div class="list-main">
                          <span class="list-title">{c.name}</span>
                          <span class="list-sub">{c.auth ? `Uses ${c.name} tools in new chats` : "Sign in under Settings, Connectors, before it works"}</span>
                        </div>
                        <Toggle label={`Use ${c.name}`} checked={enabled().includes(c.id)} onChange={(on) => setEnabled((ids) => toggleId(ids, c.id, on))} />
                      </div>
                    )}
                  </For>
                </div>
              </Show>
            </div>
          </Show>

          <Show when={editing && cli() && checkinValue()}>
            {(value) => <CheckInsField agent={props.agent!} value={value()} status={checkinStatus()} onChange={setCheckins} />}
          </Show>

          <Show when={!local()}>
            <div class="field wide">
              <span>Mac apps</span>
              <Show when={connectorsHere()} fallback={<p class="hint">Mac apps only work for familiars on this Mac.</p>}>
                <div class="list connector-toggles">
                  <For each={macApps()}>
                    {(app) => (
                      <div class="list-row">
                        <div class="list-main">
                          <span class="list-title">{app.name}</span>
                          <span class="list-sub">{app.description}</span>
                        </div>
                        <Toggle label={`Use ${app.name}`} checked={app.on} onChange={(on) => setMacApps((list) => list.map((a) => (a.id === app.id ? { ...a, on } : a)))} />
                      </div>
                    )}
                  </For>
                </div>
                <p class="hint">macOS asks the first time a familiar uses each app. The tools appear in new chats.</p>
              </Show>
            </div>

            <div class="field wide">
              <span>Gmail and Slack</span>
              <Show when={connectorsHere()} fallback={<p class="hint">Gmail and Slack tools only work for familiars on this Mac.</p>}>
                <div class="list connector-toggles">
                  <For each={mailSources()}>
                    {(source) => (
                      <div class="list-row">
                        <div class="list-main">
                          <span class="list-title">{source.name}</span>
                          <span class="list-sub" style={{ "white-space": "normal", "overflow-wrap": "anywhere" }}>{familiarSourceLine(source)}</span>
                        </div>
                        <Toggle
                          label={`Read ${source.name}`}
                          checked={source.on}
                          disabled={!source.account && !source.on}
                          onChange={(on) => setMailSources((list) => list.map((m) => (m.source === source.source ? { ...m, on } : m)))}
                        />
                      </div>
                    )}
                  </For>
                </div>
                <p class="hint">Read only, with the access you gave in Settings, under Channels. Replies go to your Drafts for you to send. The tools appear in new chats.</p>
              </Show>
            </div>

            <Show when={connectorsHere()}>
              <div class="field wide">
                <span>Skills</span>
                <Show when={skills().length > 0} fallback={<p class="hint">Add skills in Settings, under Skills, then turn them on here. Familiars can save their own too.</p>}>
                  <div class="list connector-toggles">
                    <For each={skills()}>
                      {(s) => (
                        <div class="list-row">
                          <div class="list-main">
                            <span class="list-title">{s.name}</span>
                            <span class="list-sub" title={s.description}>
                              {s.description}
                            </span>
                          </div>
                          <Toggle label={`Use ${s.name}`} checked={skillsOn().includes(s.name)} onChange={(on) => setSkillsOn((names) => toggleId(names, s.name, on))} />
                        </div>
                      )}
                    </For>
                  </div>
                </Show>
              </div>
            </Show>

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

        <Show when={savedPending()}>
          {(saved) => (
            <p class="hint" role="status">
              {saved().name} is saved, but {saved().host} didn't answer, so its setup is pending. Grimoire finishes it when that computer
              connects. Until then, chats and rituals with {saved().name} say it's offline.
            </p>
          )}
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
          <Show
            when={savedPending()}
            fallback={
              <button class="primary" type="submit" disabled={saving() || !name().trim() || needsAgent() || (local() && !model())}>
                {editing ? "Save changes" : "Summon familiar"}
              </button>
            }
          >
            {(saved) => (
              <button type="button" class="primary" onClick={() => props.onSaved(saved())}>
                Open {saved().name}
              </button>
            )}
          </Show>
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
              <Show when={props.onImported}>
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
