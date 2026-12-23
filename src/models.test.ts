import { expect, test } from "bun:test";
import type { Agent, ModelOption } from "./api";
import { effortName, modelListHint, modelName, runningModelName, switchNotes } from "./models";

const codex: ModelOption[] = [
  { id: "gpt-6.2-sol", name: "GPT-6.2-Sol", description: "", efforts: ["low"], defaultEffort: "low", isDefault: true },
];

test("local model tags stay exact after switching away from the last response", () => {
  const agent = { provider: "ollama", model: "gemma", activeModel: "gemma:4b" } as Agent;
  expect(runningModelName(agent)).toBe("gemma");
  // Copilot model ids look like Claude and GPT ids, but name the exact Copilot model.
  expect(runningModelName({ provider: "copilot", model: "claude-sonnet-4.5" } as Agent)).toBe("claude-sonnet-4.5");
});

test("model ids read as product names", () => {
  expect(modelName("claude-opus-5-5")).toBe("Opus 5.5");
  expect(modelName("sonnet")).toBe("Sonnet");
  expect(modelName("gpt-6.2-sol", codex)).toBe("GPT-6.2-Sol");
  expect(modelName("gpt-6.1-terra")).toBe("GPT-6.1-Terra");
  expect(modelName("custom-model-x")).toBe("custom-model-x");
});

test("the running model prefers the choice, then what the agent reported, then the default", () => {
  const agent = { model: null, activeModel: null } as unknown as Agent;
  expect(runningModelName(agent, codex)).toBe("GPT-6.2-Sol");
  expect(runningModelName({ ...agent, activeModel: "claude-haiku-5-5" }, codex)).toBe("Haiku 5.5");
  expect(runningModelName({ ...agent, model: "opus", activeModel: "claude-haiku-5-5" })).toBe("Opus");
  expect(runningModelName({ ...agent, model: "opus", activeModel: "claude-opus-5-5" })).toBe("Opus 5.5");
});

test("cloud chat directs setup to the right provider and preserves exact model ids", () => {
  expect(modelListHint("google", [], "refresh")).toContain("Connect Google Gemini");
  expect(modelListHint("google", null, "refresh")).toContain("Check OpenCode");
  expect(modelListHint("copilot", null, "refresh")).toContain("Sign in to GitHub Copilot");
  expect(modelListHint("ollama", [], "refresh")).toContain("Download");
  expect(runningModelName({ provider: "openrouter", model: "vendor/model:free" } as Agent)).toBe("vendor/model:free");
});

test("coding agents point to their own row in Models & plans", () => {
  expect(modelListHint("opencode-agent", null, "refresh")).toBe("Check OpenCode in Models & plans, then refresh.");
  expect(modelListHint("muse", [], "refresh")).toBe("");
  expect(runningModelName({ provider: "antigravity", model: "gemini-4-neon", activeModel: "gemini-4-neon" } as Agent)).toBe("gemini-4-neon");
  expect(effortName("persistent")).toBe("Persistent");
});

test("ACP shows the saved name and directs empty catalogs to setup", () => {
  expect(runningModelName({ provider: "acp", model: "Gemini CLI#unique-id" } as Agent)).toBe("Gemini CLI");
  expect(modelListHint("acp", [], "refresh")).toContain("Add an ACP agent");
});

test("switching provider says what stops working", () => {
  const said = (from: Parameters<typeof switchNotes>[0], to: Parameters<typeof switchNotes>[0]) => switchNotes(from, to).join(" ");
  expect(switchNotes("codex", "claude")).toHaveLength(1);
  expect(switchNotes("ollama", "claude")).toHaveLength(1);
  expect(said("claude", "antigravity")).toContain("Local connectors, check-ins");
  expect(said("claude", "antigravity")).not.toContain("only chat");
  expect(said("codex", "ollama")).toContain("only chat");
  expect(said("codex", "ollama")).toContain("Local connectors, check-ins");
  expect(said("antigravity", "ollama")).not.toContain("check-ins");
  expect(said("codex", "acp")).toContain("its own tools");
});
