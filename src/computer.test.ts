import { expect, test } from "bun:test";
import type { Agent } from "./api";
import { localFamiliars, newestFirst, sessionText, type ComputerSession } from "./computer";

const session: ComputerSession = { agentId: "r1", name: "Researcher", asking: false, person: false, startedAt: 0, log: [] };

test("only familiars on this Mac can control it", () => {
  const agents = [
    { id: "text", provider: "ollama", host: null, home: null },
    { id: "here", provider: "claude", host: null, home: null },
    { id: "ssh", host: "me@studio.local", home: null },
    { id: "peer:mac:a", host: null, home: { peerId: "mac" } },
  ] as unknown as Agent[];
  expect(localFamiliars(agents).map((a) => a.id)).toEqual(["here"]);
});

test("says who has the Mac", () => {
  expect(sessionText({ ...session, asking: true })).toContain("asking");
  expect(sessionText({ ...session, person: true })).toBe("You've taken over. Researcher waits until you hand back.");
  expect(sessionText(session)).toBe("Researcher is controlling your Mac.");
});

test("lists the latest actions first", () => {
  const log = [1, 2, 3].map((at) => ({ at, text: `${at}`, ok: true }));
  expect(newestFirst(log).map((e) => e.at)).toEqual([3, 2, 1]);
  expect(newestFirst(log, 2).map((e) => e.at)).toEqual([3, 2]);
  expect(log.map((e) => e.at)).toEqual([1, 2, 3]);
});
