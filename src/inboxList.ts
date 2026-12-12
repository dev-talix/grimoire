import type { Draft, InboxItem, InboxOption } from "./api";

export type InboxFilter = "all" | "questions" | "approvals" | "drafts";

export const FILTERS: { id: InboxFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "questions", label: "Questions" },
  { id: "approvals", label: "Approvals" },
  { id: "drafts", label: "Drafts" },
];

export interface InboxGroup {
  agentId: string;
  items: InboxItem[];
  drafts: Draft[];
}

export const isApproval = (item: InboxItem) => item.kind !== "question";

/** The item's options with the recommended one first, the rest in their original order. */
export function optionsInOrder(item: InboxItem): InboxOption[] {
  const recommended = item.options.filter((o) => o.value === item.recommended);
  return [...recommended, ...item.options.filter((o) => o.value !== item.recommended)];
}

const waitingDrafts = (drafts: Draft[]) => drafts.filter((d) => d.state === "draft");

/** How many entries each filter shows. Only drafts still waiting to be sent count. */
export function filterCounts(items: InboxItem[], drafts: Draft[]): Record<InboxFilter, number> {
  const approvals = items.filter(isApproval).length;
  const waiting = waitingDrafts(drafts).length;
  return { all: items.length + waiting, questions: items.length - approvals, approvals, drafts: waiting };
}

/**
 * Entries grouped by familiar. Approvals come first everywhere, since they time out in two minutes;
 * then questions and then drafts, oldest first. A familiar's place follows its most urgent entry.
 */
export function groupByFamiliar(items: InboxItem[], drafts: Draft[] = [], filter: InboxFilter = "all"): InboxGroup[] {
  const keepItem = (i: InboxItem) => filter === "all" || (filter === "approvals" ? isApproval(i) : filter === "questions" && !isApproval(i));
  const entries = [
    ...items.filter(keepItem).map((item) => ({ rank: isApproval(item) ? 0 : 1, at: item.createdAt ?? 0, agentId: item.agentId, item })),
    ...(filter === "all" || filter === "drafts" ? waitingDrafts(drafts) : []).map((draft) => ({ rank: 2, at: draft.createdAt, agentId: draft.agentId, draft })),
  ].sort((a, b) => a.rank - b.rank || a.at - b.at);
  const groups = new Map<string, InboxGroup>();
  for (const entry of entries) {
    const group = groups.get(entry.agentId) ?? { agentId: entry.agentId, items: [], drafts: [] };
    if ("item" in entry) group.items.push(entry.item);
    else group.drafts.push(entry.draft);
    groups.set(entry.agentId, group);
  }
  return [...groups.values()];
}
