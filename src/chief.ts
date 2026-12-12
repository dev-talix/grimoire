import { invoke } from "@tauri-apps/api/core";
import { isTextOnly, type Agent } from "./api";

/** How far the chief of staff may act on its own. The backend enforces each level. */
export type Autonomy = "plan" | "ask" | "auto";

export interface ChiefConfig {
  agentId: string;
  autonomy: Autonomy;
  /** The familiars the chief may hand work to. */
  workers: string[];
  maxHandoffs: number;
  /** Changes on every save that changes anything. Goals started under an older one stop. */
  grantId: string;
  updatedAt: number;
}

export interface ChiefSettings {
  /** Null turns the chief of staff off. */
  agentId: string | null;
  autonomy: Autonomy;
  workers: string[];
  maxHandoffs: number;
}

export type RunStatus = "planning" | "working" | "done" | "failed" | "cancelled" | "stale";
export type TaskStatus = "approval" | "running" | "done" | "late" | "failed" | "denied" | "interrupted";

export interface ChiefTask {
  id: string;
  runId: string;
  workerId: string;
  workerName: string;
  task: string;
  status: TaskStatus;
  result: string | null;
  verdict: "pass" | "fail" | null;
  checkNote: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface ChiefRun {
  id: string;
  chiefId: string;
  goal: string;
  /** "panel", "chat", or the id of the familiar that routed it. */
  origin: string;
  status: RunStatus;
  reply: string | null;
  note: string | null;
  autonomy: Autonomy;
  createdAt: number;
  updatedAt: number;
  tasks: ChiefTask[];
  events: { text: string; at: number }[];
}

export interface ChiefOverview {
  config: ChiefConfig | null;
  runs: ChiefRun[];
}

export const CHIEF_CHANGED = "chief_changed";
export const MAX_HANDOFFS = 12;

export const chiefApi = {
  overview: () => invoke<ChiefOverview>("chief_overview"),
  saveSettings: (settings: ChiefSettings) => invoke<ChiefOverview>("chief_save_settings", { settings }),
  start: (goal: string) => invoke<ChiefOverview>("chief_start", { goal }),
  cancel: (runId: string) => invoke<ChiefOverview>("chief_cancel", { runId }),
};

export const AUTONOMY: { value: Autonomy; label: string; about: string }[] = [
  { value: "plan", label: "Plan only", about: "It sees who's free and proposes who should do what. It can't hand work to anyone." },
  { value: "ask", label: "Ask me first", about: "It can hand work to the familiars you allow, and you approve each handoff before it goes." },
  { value: "auto", label: "Within limits", about: "It hands work to the familiars you allow without asking, up to the cap per goal." },
];

export const RUN_STATUS: Record<RunStatus, string> = {
  planning: "Planning",
  working: "Working",
  done: "Done",
  failed: "Failed",
  cancelled: "Stopped",
  stale: "Settings changed",
};

export const TASK_STATUS: Record<TaskStatus, string> = {
  approval: "Waiting for you",
  running: "Working",
  done: "Back",
  late: "Late",
  failed: "Failed",
  denied: "Not allowed",
  interrupted: "Interrupted",
};


/** Familiars that can be chief: on this Mac, with a CLI provider, since the chief needs Grimoire's tools. */
export function eligibleChiefs(agents: Agent[]): Agent[] {
  return agents.filter((a) => !a.home && !a.host && !isTextOnly(a.provider));
}

/** Familiars the chief can use: any saved on this Mac, but not the chief itself. */
export function eligibleWorkers(agents: Agent[], chiefId: string | null): Agent[] {
  return agents.filter((a) => !a.home && a.id !== chiefId);
}

export function isActive(run: ChiefRun): boolean {
  return run.status === "planning" || run.status === "working";
}

function names(ids: string[], agents: Agent[]): string {
  const list = ids.map((id) => agents.find((a) => a.id === id)?.name ?? "a deleted familiar");
  if (list.length <= 1) return list.join("");
  return `${list.slice(0, -1).join(", ")} and ${list[list.length - 1]}`;
}

/** What the saved settings let the chief do, one sentence per line. */
export function scopeLines(config: ChiefConfig, agents: Agent[]): string[] {
  const chief = agents.find((a) => a.id === config.agentId)?.name ?? "The chief";
  const lines = [`${chief} is your chief of staff.`];
  if (config.autonomy === "plan") {
    lines.push("It can only plan. It can't hand work to anyone, including with ask_familiar or message_familiar.");
  } else if (config.workers.length === 0) {
    lines.push("You haven't allowed any familiars yet, so it can't hand work to anyone.");
  } else {
    const approval = config.autonomy === "ask" ? "You approve each handoff before it goes." : "It doesn't ask you before each handoff.";
    lines.push(`It can hand work only to ${names(config.workers, agents)}. ${approval}`);
    lines.push(`It can make up to ${config.maxHandoffs} handoff${config.maxHandoffs === 1 ? "" : "s"} per goal, and it must check each result before it replies.`);
  }
  lines.push(
    "It never changes anyone's access. Each familiar works with its own access, and your Permissions settings and approval prompts still apply.",
  );
  return lines;
}

/** Who gave the chief a goal. */
export function originLabel(origin: string, agents: Agent[]): string {
  if (origin === "panel") return "From this page";
  if (origin === "chat") return "From its chat";
  return `Routed by ${agents.find((a) => a.id === origin)?.name ?? "a deleted familiar"}`;
}

export function settingsFrom(config: ChiefConfig | null): ChiefSettings {
  return config
    ? { agentId: config.agentId, autonomy: config.autonomy, workers: [...config.workers], maxHandoffs: config.maxHandoffs }
    : { agentId: null, autonomy: "ask", workers: [], maxHandoffs: 4 };
}

export function sameSettings(a: ChiefSettings, b: ChiefSettings): boolean {
  const sorted = (w: string[]) => [...w].sort().join("\n");
  return a.agentId === b.agentId && a.autonomy === b.autonomy && a.maxHandoffs === b.maxHandoffs && sorted(a.workers) === sorted(b.workers);
}
