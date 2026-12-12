import { describe, expect, test } from "bun:test";
import { categories, contents, editProblem, fromEdit, installedFrom, matchesSearch, toEdit, type FamiliarTemplate } from "./collections";
import type { Agent } from "./api";

const template: FamiliarTemplate = {
  id: "meeting-prep",
  name: "Meeting Prep",
  summary: "Writes a brief before each meeting.",
  category: "Productivity",
  tags: ["calendar"],
  avatar: { shape: "tome", eyes: "dot", color: "#2f9e76" },
  instructions: ["You are Meeting Prep.", "Keep briefs to one page."],
  skills: [{ name: "meeting-brief", description: "Use before a meeting.", body: "1. Find attendees." }],
  rituals: [{ name: "Tomorrow", prompt: "Prep tomorrow.", schedule: { kind: "daily", time: "17:00", days: [1, 2, 3, 4, 5] } }],
  connectors: ["granola"],
  examples: ["Prep me for my 2pm."],
};

describe("review form", () => {
  test("connectors start unticked when installing and ticked when sharing", () => {
    expect(toEdit(template, false).connectors[0].include).toBe(false);
    expect(toEdit(template, true).connectors[0].include).toBe(true);
    expect(fromEdit(toEdit(template, false), template).connectors).toEqual([]);
  });

  test("keeps only ticked rows, trims text, and keeps the base's id and avatar", () => {
    const edit = toEdit(template, true);
    edit.name = "  Prep Pal ";
    edit.instructions[1].include = false;
    edit.rituals[0].include = false;
    edit.examples.push({ id: "new0", include: true, value: "   " });
    const out = fromEdit(edit, template);
    expect(out.name).toBe("Prep Pal");
    expect(out.instructions).toEqual(["You are Meeting Prep."]);
    expect(out.rituals).toEqual([]);
    expect(out.examples).toEqual(["Prep me for my 2pm."]);
    expect(out.id).toBe("meeting-prep");
    expect(out.avatar).toEqual(template.avatar);
  });

  test("names the first problem, ignoring rows left out", () => {
    expect(editProblem(toEdit(template, false))).toBeNull();
    const edit = toEdit(template, false);
    edit.skills[0].value = { ...edit.skills[0].value, name: "Bad Name" };
    expect(editProblem(edit)).toContain("lowercase");
    edit.skills[0].include = false;
    expect(editProblem(edit)).toBeNull();
    edit.instructions[0].value = "x".repeat(1001);
    expect(editProblem(edit)).toContain("Instruction 1");
    expect(editProblem({ ...toEdit(template, false), name: " " })).toContain("name");
    const blank = toEdit(template, false);
    blank.rituals[0].value = { ...blank.rituals[0].value, prompt: " " };
    expect(editProblem(blank)).toContain("prompt");
  });
});

describe("browsing", () => {
  test("search matches every word across name, summary, tags, and examples", () => {
    expect(matchesSearch(template, "")).toBe(true);
    expect(matchesSearch(template, "calendar brief")).toBe(true);
    expect(matchesSearch(template, "2pm")).toBe(true);
    expect(matchesSearch(template, "calendar invoices")).toBe(false);
  });

  test("lists categories once, sorted", () => {
    expect(categories([template, { ...template, category: "Engineering" }, { ...template, category: "" }])).toEqual(["Engineering", "Productivity"]);
  });

  test("names familiars made from a template that still exist", () => {
    const agents = [{ id: "a1", name: "Meeting Prep" }] as Agent[];
    const installs = [
      { agentId: "a1", templateId: "meeting-prep", origin: "bundled" as const, examples: [] },
      { agentId: "gone", templateId: "meeting-prep", origin: "bundled" as const, examples: [] },
      { agentId: "a2", templateId: "", origin: "file" as const, examples: [] },
    ];
    expect(installedFrom("meeting-prep", installs, agents)).toEqual(["Meeting Prep"]);
  });

  test("sums up what a template holds", () => {
    expect(contents(template)).toBe("2 instructions, 1 skill, 1 ritual, 1 example prompt");
    expect(contents({ ...template, instructions: [], skills: [], rituals: [], examples: [] })).toBe("");
  });
});
