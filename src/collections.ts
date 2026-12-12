import { invoke } from "@tauri-apps/api/core";
import type { Access, Agent, Provider, Schedule } from "./api";
import type { Avatar } from "./avatar";
import { skillRowProblem } from "./skills";

export interface TemplateSkill {
  name: string;
  description: string;
  body: string;
}

export interface TemplateRitual {
  name: string;
  prompt: string;
  schedule: Schedule;
}

/** A familiar template: bundled, proposed by a familiar, or read from a shared file. */
export interface FamiliarTemplate {
  /** A bundled template's id. Empty for proposals and files. */
  id: string;
  name: string;
  summary: string;
  category: string;
  tags: string[];
  avatar: Avatar | null;
  /** Each becomes a memory rule. */
  instructions: string[];
  skills: TemplateSkill[];
  rituals: TemplateRitual[];
  /** Connector catalog ids, suggested only. */
  connectors: string[];
  examples: string[];
}

/** A secret blocks sharing; the rest are for the person to check. */
export interface Warning {
  secret: boolean;
  text: string;
}

export interface Proposal {
  id: string;
  agentId: string;
  agentName: string;
  template: FamiliarTemplate;
  createdAt: number;
  warnings: Warning[];
}

export type Origin = "bundled" | "file" | "proposal";

export interface Install {
  agentId: string;
  templateId: string;
  origin: Origin;
  examples: string[];
}

export interface Overview {
  templates: FamiliarTemplate[];
  proposals: Proposal[];
  installs: Install[];
}

export interface ShareDraft {
  template: FamiliarTemplate;
  notes: string[];
  warnings: Warning[];
}

export interface Picked {
  file: string;
  template: FamiliarTemplate;
  notes: string[];
  warnings: Warning[];
}

export interface Installed {
  agentId: string;
  name: string;
  notes: string[];
}

export interface InstallRequest {
  template: FamiliarTemplate;
  provider: Provider;
  access: Access;
  avatar: Avatar;
  origin: Origin;
  proposalId: string | null;
}

export const collections = {
  overview: () => invoke<Overview>("collections_overview"),
  install: (request: InstallRequest) => invoke<Installed>("collections_install", { request }),
  dismiss: (id: string) => invoke<void>("collections_dismiss", { id }),
  shareDraft: (agentId: string) => invoke<ShareDraft>("collections_share_draft", { agentId }),
  shareSave: (template: FamiliarTemplate) => invoke<string | null>("collections_share_save", { template }),
  importFile: () => invoke<Picked | null>("collections_import_file"),
};

export const CHANGED = "collections_changed";

/** A row the person can leave out. */
export interface Row<T> {
  id: string;
  include: boolean;
  value: T;
}

/** A template as the review form edits it. */
export interface Edit {
  name: string;
  summary: string;
  category: string;
  instructions: Row<string>[];
  skills: Row<TemplateSkill>[];
  rituals: Row<TemplateRitual>[];
  connectors: Row<string>[];
  examples: Row<string>[];
}

const rows = <T>(prefix: string, list: T[], include = true): Row<T>[] => list.map((value, i) => ({ id: `${prefix}${i}`, include, value }));

/**
 * The review form's starting state. Connectors start unticked when installing, so adding one is
 * always the person's choice; when sharing they start ticked, since they're the familiar's own.
 */
export function toEdit(t: FamiliarTemplate, connectorsOn: boolean): Edit {
  return {
    name: t.name,
    summary: t.summary,
    category: t.category,
    instructions: rows("i", t.instructions),
    skills: rows("s", t.skills),
    rituals: rows("r", t.rituals),
    connectors: rows("c", t.connectors, connectorsOn),
    examples: rows("e", t.examples),
  };
}

const kept = <T>(list: Row<T>[]) => list.filter((r) => r.include).map((r) => r.value);

/** The template the form describes, keeping `base`'s id, tags, and avatar. */
export function fromEdit(edit: Edit, base: FamiliarTemplate): FamiliarTemplate {
  return {
    ...base,
    name: edit.name.trim(),
    summary: edit.summary.trim(),
    category: edit.category.trim(),
    instructions: kept(edit.instructions).map((s) => s.trim()).filter(Boolean),
    skills: kept(edit.skills),
    rituals: kept(edit.rituals),
    connectors: kept(edit.connectors),
    examples: kept(edit.examples).map((s) => s.trim()).filter(Boolean),
  };
}

/** Why the form can't be sent as it stands, or null. The backend checks again. */
export function editProblem(edit: Edit): string | null {
  const name = edit.name.trim();
  if (!name || name.length > 60) return "Give the familiar a name of 1 to 60 characters.";
  if (edit.summary.trim().length > 300) return "Keep the summary to 300 characters.";
  const long = kept(edit.instructions).findIndex((s) => s.trim().length > 1000);
  if (long >= 0) return `Instruction ${long + 1} is over 1000 characters. Split it in two.`;
  for (const skill of kept(edit.skills)) {
    const problem = skillRowProblem({ id: "", include: true, ...skill });
    if (problem) return `${skill.name || "A skill"}: ${problem}`;
  }
  for (const ritual of kept(edit.rituals)) {
    if (!ritual.name.trim()) return "Give each ritual a name.";
    if (!ritual.prompt.trim()) return `The ritual ${ritual.name} needs a prompt.`;
  }
  if (kept(edit.examples).some((s) => s.trim().length > 300)) return "Keep each example prompt to 300 characters.";
  return null;
}

/** Every word of `query` appears in the template's name, summary, category, tags, or examples. */
export function matchesSearch(t: FamiliarTemplate, query: string): boolean {
  const hay = [t.name, t.summary, t.category, ...t.tags, ...t.examples].join(" ").toLowerCase();
  return query.toLowerCase().split(/\s+/).filter(Boolean).every((word) => hay.includes(word));
}

/** The categories in use, sorted. */
export function categories(list: FamiliarTemplate[]): string[] {
  return [...new Set(list.map((t) => t.category).filter(Boolean))].sort();
}

/** The familiars made from the bundled template `id`, by name. */
export function installedFrom(id: string, installs: Install[], agents: Agent[]): string[] {
  return installs.filter((i) => i.templateId === id).flatMap((i) => agents.find((a) => a.id === i.agentId)?.name ?? []);
}

/** "2 skills, 1 ritual, 3 example prompts", for a template card. */
export function contents(t: FamiliarTemplate): string {
  const count = (n: number, one: string, many: string) => (n ? [`${n} ${n === 1 ? one : many}`] : []);
  return [
    ...count(t.instructions.length, "instruction", "instructions"),
    ...count(t.skills.length, "skill", "skills"),
    ...count(t.rituals.length, "ritual", "rituals"),
    ...count(t.examples.length, "example prompt", "example prompts"),
  ].join(", ");
}
