import { describe, expect, test } from "bun:test";
import type { Agent } from "./api";
import { eligibleChiefs, eligibleWorkers, originLabel, sameSettings, scopeLines, settingsFrom, type ChiefConfig } from "./chief";

const agent = (id: string, name: string, extra: Partial<Agent> = {}): Agent =>
  ({ id, name, provider: "claude", host: null, home: null, ...extra }) as Agent;

const agents = [
  agent("c", "Chief"),
  agent("r", "Researcher"),
  agent("w", "Writer"),
  agent("o", "Llama", { provider: "ollama" }),
  agent("s", "Studio", { host: "me@studio" }),
  agent("peer:m:x", "Away", { home: { peerId: "m", name: "Air", online: true } }),
];

const config = (extra: Partial<ChiefConfig> = {}): ChiefConfig => ({
  agentId: "c",
  autonomy: "ask",
  workers: ["r", "w"],
  maxHandoffs: 3,
  grantId: "g",
  updatedAt: 0,
  ...extra,
});

describe("chief of staff", () => {
  test("only familiars here with tools can be chief, and workers exclude the chief and linked Macs", () => {
    expect(eligibleChiefs(agents).map((a) => a.id)).toEqual(["c", "r", "w"]);
    expect(eligibleWorkers(agents, "c").map((a) => a.id)).toEqual(["r", "w", "o", "s"]);
  });

  test("the scope says who it can use and what still applies", () => {
    const lines = scopeLines(config(), agents);
    expect(lines[0]).toBe("Chief is your chief of staff.");
    expect(lines[1]).toBe("It can hand work only to Researcher and Writer. You approve each handoff before it goes.");
    expect(lines[2]).toContain("up to 3 handoffs per goal");
    expect(lines.at(-1)).toContain("never changes anyone's access");
    expect(scopeLines(config({ autonomy: "plan" }), agents)[1]).toContain("can only plan");
    expect(scopeLines(config({ autonomy: "auto", workers: [] }), agents)[1]).toContain("haven't allowed any");
    expect(scopeLines(config({ autonomy: "auto", workers: ["gone"], maxHandoffs: 1 }), agents)[1]).toBe(
      "It can hand work only to a deleted familiar. It doesn't ask you before each handoff.",
    );
  });

  test("labels where a goal came from", () => {
    expect(originLabel("panel", agents)).toBe("From this page");
    expect(originLabel("r", agents)).toBe("Routed by Researcher");
  });

  test("compares settings regardless of worker order", () => {
    const saved = settingsFrom(config());
    expect(sameSettings(saved, { ...saved, workers: ["w", "r"] })).toBe(true);
    expect(sameSettings(saved, { ...saved, autonomy: "auto" })).toBe(false);
    expect(settingsFrom(null).agentId).toBeNull();
  });
});
