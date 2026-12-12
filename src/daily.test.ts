import { expect, test } from "bun:test";
import { briefStatus, canRetry, remainingEvents, type Brief } from "./daily";

const start = new Date(2026, 4, 3, 9).getTime();
const run: Brief = {
  id: "first", startedAt: start, scheduled: false,
  sections: [
    { source: "calendar", checkedAt: start, items: [], error: null },
    { source: "mail", checkedAt: start, items: [], error: "Offline" },
    { source: "github", checkedAt: null, items: [], error: null },
  ],
};

test("a failed source and an interrupted check stay distinct from an empty result", () => {
  expect(briefStatus(run, "first").state).toBe("Checking sources");
  expect(briefStatus(run, null)).toMatchObject({ state: "Needs attention", done: 1, count: 0 });
  expect(briefStatus({ ...run, sections: [run.sections[0]] }, null).state).toBe("Complete");
});

test("retry never reads a disabled source or backfills yesterday with today’s data", () => {
  const config = { time: null, sources: run.sections.map((s) => s.source) };
  expect(canRetry(run, config, start + 1000)).toBe(true);
  expect(canRetry(run, { time: null, sources: ["calendar", "github"] }, start)).toBe(false);
  expect(canRetry(run, config, start + 86400000)).toBe(false);
});

test("Home shows upcoming events from today’s brief and drops them when they end", () => {
  const event = { title: "Design review", detail: "Personal", url: null, endsAt: start + 60000 };
  const calendar = { ...run, sections: [{ ...run.sections[0], items: [event] }] };
  expect(remainingEvents(calendar, start)).toEqual([event]);
  expect(remainingEvents(calendar, event.endsAt)).toEqual([]);
  expect(remainingEvents(calendar, start - 86400000)).toEqual([]);
});
