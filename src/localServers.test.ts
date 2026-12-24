import { describe, expect, test } from "bun:test";
import type { Agent } from "./api";
import { eligibleAgents, localStatus, parseArgs, parseEnv, type LocalServer } from "./localServers";

const server = (over: Partial<LocalServer> = {}): LocalServer => ({
  id: "s1",
  name: "Convex",
  key: "convex",
  preset: "convex",
  command: "/Users/me/app/node_modules/.bin/convex",
  args: ["mcp", "start"],
  env: [],
  agents: [],
  createdAt: 0,
  problem: null,
  missingEnv: [],
  ...over,
});

describe("parseArgs", () => {
  test("takes one argument per line without splitting on spaces or quotes", () => {
    expect(parseArgs("mcp\n start \n\n--project-dir\n/Users/me/My App\n'quoted'")).toEqual(["mcp", "start", "--project-dir", "/Users/me/My App", "'quoted'"]);
  });
});

describe("parseEnv", () => {
  test("splits names on commas, spaces, and lines, once each", () => {
    expect(parseEnv("MAILGUN_API_KEY, MAILGUN_API_REGION\nMAILGUN_API_KEY")).toEqual(["MAILGUN_API_KEY", "MAILGUN_API_REGION"]);
    expect(parseEnv("  ")).toEqual([]);
  });
});

describe("eligibleAgents", () => {
  test("keeps Claude and Codex familiars on this Mac", () => {
    const agent = (id: string, provider: Agent["provider"], host: string | null = null) => ({ id, name: id, provider, host }) as Agent;
    const found = eligibleAgents([agent("a", "claude"), agent("b", "codex"), agent("c", "claude", "me@studio"), agent("d", "ollama"), agent("f", "grok"), agent("peer:mac:e", "claude")]);
    expect(found.map((a) => a.id)).toEqual(["a", "b"]);
  });
});

describe("localStatus", () => {
  test("puts what keeps it from starting first, then who has it on", () => {
    expect(localStatus(server({ problem: "Nothing is installed at /x." }), {})).toBe("Nothing is installed at /x.");
    expect(localStatus(server({ missingEnv: ["MAILGUN_API_KEY"] }), {})).toBe("Grimoire's environment has no MAILGUN_API_KEY, so it won't start yet");
    expect(localStatus(server(), {})).toBe("Not on for any familiar yet");
    expect(localStatus(server({ agents: ["a", "gone"] }), { a: "Ada" })).toBe("On for Ada in their main chats");
  });
});
