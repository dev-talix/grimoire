import { invoke } from "@tauri-apps/api/core";
import type { Agent } from "./api";

/** A local MCP server whose setup Grimoire knows, as `local_connector_presets` lists it. */
export interface LocalPreset {
  id: string;
  name: string;
  description: string;
  args: string[];
  /** Environment variable names the server needs. */
  env: string[];
  /** The executable's usual file name. */
  executable: string;
  setup: string;
  docs: string;
}

/** A local connector the person set up. It holds variable names, never their values. */
export interface LocalServer {
  id: string;
  name: string;
  /** The MCP server name familiars see. */
  key: string;
  preset: string | null;
  command: string;
  args: string[];
  env: string[];
  /** Familiars that have it turned on. */
  agents: string[];
  createdAt: number;
  /** Why the executable or its arguments won't do, from a file check that runs nothing. */
  problem: string | null;
  /** Named variables Grimoire's environment doesn't have. */
  missingEnv: string[];
}

export interface NewLocalServer {
  preset?: string;
  name?: string;
  command: string;
  args?: string[];
  env?: string[];
}

export const LOCAL_CONNECTORS_CHANGED = "local_connectors_changed";

export const localApi = {
  presets: () => invoke<LocalPreset[]>("local_connector_presets"),
  list: () => invoke<LocalServer[]>("list_local_connectors"),
  add: (input: NewLocalServer) => invoke<LocalServer>("add_local_connector", { input }),
  remove: (id: string) => invoke<void>("remove_local_connector", { id }),
  setAccess: (id: string, agentIds: string[]) => invoke<LocalServer>("set_local_connector_access", { id, agentIds }),
};

/** Familiars that can use a local connector: Claude or Codex, on this Mac. */
export function eligibleAgents(agents: Agent[]): Agent[] {
  return agents.filter((a) => (a.provider === "claude" || a.provider === "codex") && !a.host && !a.id.startsWith("peer:"));
}

/** One argument per line, as typed. Nothing is split on spaces or quotes, so nothing gets interpreted. */
export function parseArgs(text: string): string[] {
  return text.split("\n").map((line) => line.trim()).filter(Boolean);
}

/** Variable names separated by commas, spaces, or lines. */
export function parseEnv(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter(Boolean))];
}

/** The line under a local connector's name. `names` maps familiar ids to names. */
export function localStatus(server: LocalServer, names: Record<string, string>): string {
  if (server.problem) return server.problem;
  if (server.missingEnv.length) return `Grimoire's environment has no ${server.missingEnv.join(", ")}, so it won't start yet`;
  const on = server.agents.map((id) => names[id]).filter(Boolean);
  return on.length ? `On for ${on.join(", ")} in their main chats` : "Not on for any familiar yet";
}
