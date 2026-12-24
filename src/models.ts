import { AGENT_NAMES, api, CLOUD_NAMES, isCli, isCloud, isLocal, isTextOnly, PROVIDER_NAMES, type AgentProvider, type CloudProvider, type Agent, type ModelOption, type Provider } from "./api";

export const CLOUD_PROVIDERS = Object.keys(CLOUD_NAMES) as CloudProvider[];
export const AGENT_PROVIDERS = Object.keys(AGENT_NAMES) as AgentProvider[];
export const PROVIDERS = ["codex", "claude", ...AGENT_PROVIDERS, "copilot", "ollama", "lmstudio", ...CLOUD_PROVIDERS, "acp"] as const;
export const DEFAULT_PROVIDER_KEY = "grimoire-new-provider";

export function preferredProvider(): Provider {
  try {
    const saved = localStorage.getItem(DEFAULT_PROVIDER_KEY);
    return PROVIDERS.find((id) => id === saved) ?? "codex";
  } catch {
    return "codex";
  }
}

const catalogs = new Map<Provider, Promise<ModelOption[]>>();

export function modelCatalog(provider: Provider): Promise<ModelOption[]> {
  if (isTextOnly(provider)) return api.listModels(provider);
  let catalog = catalogs.get(provider);
  if (!catalog) {
    catalog = api.listModels(provider);
    catalog.catch(() => catalogs.delete(provider));
    catalogs.set(provider, catalog);
  }
  return catalog;
}

/** Lists models again next time, since a new sign-in can change them. */
export const forgetModels = () => catalogs.clear();

export function modelListHint(provider: Provider, catalog: ModelOption[] | null | undefined, retry: string): string {
  if (catalog === undefined) return provider === "acp" ? "Checking agents…" : "Checking models…";
  if (catalog?.length) return "";
  if (provider === "acp") return catalog === null ? "Couldn't load saved agents. Try refreshing." : `Add an ACP agent in Models & plans, then ${retry}.`;
  const name = PROVIDER_NAMES[provider];
  if (isCloud(provider)) return catalog === null
    ? `Check OpenCode in Models & plans, then ${retry}.`
    : `Connect ${name} in Models & plans, then ${retry}.`;
  if (provider === "copilot") return catalog === null
    ? `Sign in to GitHub Copilot in Models & plans, then ${retry}.`
    : "OpenCode lists no GitHub Copilot models.";
  if (isLocal(provider)) return catalog === null
    ? `Start ${name} on this Mac, then ${retry}.`
    : `Download a chat model, then ${retry}.`;
  if (!isCli(provider)) return catalog === null ? `Check ${name} in Models & plans, then ${retry}.` : "";
  return catalog === null ? "Could not load the model list. Default still works." : "";
}

/** What a familiar on `from` can't do any more, or does differently, once it runs on `to`. */
export function switchNotes(from: Provider, to: Provider): string[] {
  const notes = [`${PROVIDER_NAMES[to]} gets the text of each chat's latest messages. It won't see older messages, attached files or what tools returned.`];
  if (to === "acp") notes.push("Grimoire's tools, connectors, skills, projects, chief of staff and attachments won't work. The agent uses its own tools.");
  else if (isTextOnly(to) && (from === "acp" || !isTextOnly(from))) notes.push("It can only chat. Files, commands, apps, connectors, skills, projects, chief of staff and attachments won't work.");
  if (isCli(from) && !isCli(to)) notes.push("Local connectors, check-ins and chat reviews stop. They need Codex or Claude.");
  if (notes.length > 1) notes.push("Grimoire keeps those settings, so they work again if you switch back.");
  return notes;
}

const EFFORT_NAMES: Record<string, string> = {
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "Extra high",
  max: "Max",
  ultra: "Ultra",
  persistent: "Persistent",
};

export const effortName = (effort: string) => EFFORT_NAMES[effort] ?? effort;

export function modelName(id: string, catalog: ModelOption[] = []): string {
  const known = catalog.find((m) => m.id === id);
  if (known?.name) return known.name;
  const claude = /^claude-([a-z]+)-(\d+)-(\d+)/.exec(id);
  if (claude) return `${claude[1][0].toUpperCase()}${claude[1].slice(1)} ${claude[2]}.${claude[3]}`;
  if (/^gpt-/.test(id)) return id.split("-").map((part, i) => (i === 0 ? "GPT" : part.charAt(0).toUpperCase() + part.slice(1))).join("-");
  if (/^[a-z]+$/.test(id)) return id[0].toUpperCase() + id.slice(1);
  return id;
}

export function runningModelName(agent: Agent, catalog: ModelOption[] = []): string {
  if (agent.provider === "acp" && agent.model) return agent.model.split("#")[0];
  if (isTextOnly(agent.provider) && agent.model) return agent.model;
  if (agent.model) {
    const resolved = agent.activeModel?.includes(agent.model) ? agent.activeModel : agent.model;
    return modelName(resolved, catalog);
  }
  if (agent.activeModel) return modelName(agent.activeModel, catalog);
  const fallback = catalog.find((m) => m.isDefault);
  return fallback ? fallback.name : "Default model";
}
