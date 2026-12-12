import { isTextOnly, type Agent } from "./api";

export interface ComputerPermissions {
  accessibility: boolean;
  screenRecording: boolean;
}

export interface ComputerEntry {
  at: number;
  text: string;
  ok: boolean;
}

/** The one familiar controlling this Mac, or asking to. */
export interface ComputerSession {
  agentId: string;
  name: string;
  /** The person hasn't answered the familiar's request yet. */
  asking: boolean;
  /** The person has taken over; the familiar's actions wait. */
  person: boolean;
  startedAt: number;
  log: ComputerEntry[];
}

export interface ComputerOverview {
  permissions: ComputerPermissions;
  /** Familiars with computer control on. */
  enabled: string[];
  session: ComputerSession | null;
}

/** A JPEG of the main display, `width` by `height` points. */
export interface ComputerFrame {
  agentId: string;
  data: string;
  width: number;
  height: number;
  at: number;
}

export type SettingsPane = "accessibility" | "screenRecording" | "automation";

export const PERMISSIONS: { key: keyof ComputerPermissions; pane: SettingsPane; name: string; why: string }[] = [
  { key: "accessibility", pane: "accessibility", name: "Accessibility", why: "Lets familiars click, type, press keys, and read apps." },
  { key: "screenRecording", pane: "screenRecording", name: "Screen Recording", why: "Lets familiars take screenshots, and you watch them." },
];

/** Familiars that can control this Mac: the ones that run on it. */
export function localFamiliars(agents: Agent[]): Agent[] {
  return agents.filter((a) => !a.host && !a.home && !isTextOnly(a.provider));
}

export function sessionText(session: ComputerSession): string {
  if (session.asking) return `${session.name} is asking to control your Mac. Answer in the approval card.`;
  if (session.person) return `You've taken over. ${session.name} waits until you hand back.`;
  return `${session.name} is controlling your Mac.`;
}

/** The session's latest actions, newest first. */
export function newestFirst(log: ComputerEntry[], limit = 12): ComputerEntry[] {
  return log.slice(-limit).reverse();
}

export function clockTime(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit", second: "2-digit" });
}
