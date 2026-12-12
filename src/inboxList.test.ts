import { expect, test } from "bun:test";
import type { Draft, InboxItem } from "./api";
import { filterCounts, groupByFamiliar, optionsInOrder } from "./inboxList";

const item = (id: string, agentId: string, kind: InboxItem["kind"], createdAt: number | null): InboxItem => ({
  id,
  kind,
  agentId,
  title: id,
  detail: "",
  options: [
    { value: "a", label: "A" },
    { value: "b", label: "B" },
    { value: "c", label: "C" },
  ],
  recommended: "b",
  createdAt,
});

const draft = (id: string, agentId: string, createdAt: number, state: Draft["state"] = "draft"): Draft => ({
  id,
  agentId,
  channel: "email",
  to: ["a@example.com"],
  subject: null,
  body: "",
  note: null,
  state,
  createdAt,
  closedAt: null,
});

test("puts the recommended option first and keeps the rest in order", () => {
  expect(optionsInOrder(item("q", "x", "question", 1)).map((o) => o.value)).toEqual(["b", "a", "c"]);
  const missing = { ...item("q", "x", "question", 1), recommended: "zzz" };
  expect(optionsInOrder(missing).map((o) => o.value)).toEqual(["a", "b", "c"]);
});

test("groups by familiar with approvals first, then questions oldest first", () => {
  const groups = groupByFamiliar([
    item("q-new", "scribe", "question", 30),
    item("q-old", "scribe", "question", 10),
    item("q-mid", "seer", "question", 20),
    item("cmd", "seer", "command", null),
  ]);
  expect(groups.map((g) => g.agentId)).toEqual(["seer", "scribe"]);
  expect(groups[0].items.map((i) => i.id)).toEqual(["cmd", "q-mid"]);
  expect(groups[1].items.map((i) => i.id)).toEqual(["q-old", "q-new"]);
  expect(groupByFamiliar([])).toEqual([]);
});

test("puts waiting drafts after decisions and leaves closed drafts out", () => {
  const items = [item("q", "scribe", "question", 10), item("cmd", "seer", "command", null)];
  const drafts = [draft("d-new", "scribe", 40), draft("d-old", "oracle", 5), draft("d-sent", "seer", 1, "sent")];
  const groups = groupByFamiliar(items, drafts);
  expect(groups.map((g) => g.agentId)).toEqual(["seer", "scribe", "oracle"]);
  expect(groups[0].drafts).toEqual([]);
  expect(groups[1].drafts.map((d) => d.id)).toEqual(["d-new"]);
});

test("filters to one kind of entry and counts each kind", () => {
  const items = [item("q", "scribe", "question", 10), item("cmd", "seer", "command", null), item("file", "seer", "file", null)];
  const drafts = [draft("d", "scribe", 40), draft("d-gone", "scribe", 1, "discarded")];
  expect(filterCounts(items, drafts)).toEqual({ all: 4, questions: 1, approvals: 2, drafts: 1 });
  const ids = (filter: Parameters<typeof groupByFamiliar>[2]) =>
    groupByFamiliar(items, drafts, filter).flatMap((g) => [...g.items.map((i) => i.id), ...g.drafts.map((d) => d.id)]);
  expect(ids("questions")).toEqual(["q"]);
  expect(ids("approvals")).toEqual(["cmd", "file"]);
  expect(ids("drafts")).toEqual(["d"]);
  expect(ids("all")).toEqual(["cmd", "file", "q", "d"]);
});
