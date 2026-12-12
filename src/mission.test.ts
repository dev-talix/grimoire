import { expect, test } from "bun:test";
import type { MissionJob } from "./api";
import { canClear, canRetry, isEmpty, jobNote, summary } from "./mission";

const job = (patch: Partial<MissionJob>): MissionJob => ({
  messageId: 1,
  agentId: "a",
  chatId: "c",
  chatTitle: "Notes",
  currentChat: true,
  state: "interrupted",
  text: "Refactor the parser",
  source: null,
  hasAttachments: false,
  reason: "Grimoire closed while it was working.",
  queuedAt: 1,
  startedAt: 2,
  endedAt: 3,
  toolSteps: 0,
  ...patch,
});

test("offers a retry only for the person's own text that stopped", () => {
  expect(canRetry(job({}))).toBe(true);
  expect(canRetry(job({ state: "paused" }))).toBe(true);
  expect(canRetry(job({ state: "running" }))).toBe(false);
  expect(canRetry(job({ state: "queued" }))).toBe(false);
  expect(canRetry(job({ source: "Ritual: Morning" }))).toBe(false);
  expect(canRetry(job({ hasAttachments: true }))).toBe(false);
  expect(canRetry(job({ text: "  " }))).toBe(false);
});

test("clears only jobs that ended", () => {
  expect([canClear(job({})), canClear(job({ state: "paused" })), canClear(job({ state: "running" })), canClear(job({ state: "queued" }))]).toEqual([
    true,
    true,
    false,
    false,
  ]);
});

test("warns before a retry that could repeat tool steps", () => {
  expect(jobNote(job({ toolSteps: 2 }))).toBe(
    "Grimoire closed while it was working. It took 2 tool steps first, so check what already happened before you retry.",
  );
  expect(jobNote(job({ toolSteps: 1 }))).toContain("1 tool step first");
  expect(jobNote(job({}))).toBe("Grimoire closed while it was working. It hadn't used any tools yet.");
  expect(jobNote(job({ state: "paused", reason: null }))).toBe("Paused before it finished. The chat says why.");
  expect(jobNote(job({ state: "running" }))).toBeNull();
});

test("summarizes a message by its first line", () => {
  expect(summary("\n# Plan the launch\nmore")).toBe("Plan the launch");
  expect(summary("")).toBe("(no text)");
  expect(isEmpty({ jobs: [], casts: [] })).toBe(true);
  expect(isEmpty({ jobs: [job({})], casts: [] })).toBe(false);
});
