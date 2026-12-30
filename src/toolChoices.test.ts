import { expect, spyOn, test } from "bun:test";
import { createRoot, createSignal } from "solid-js";
import { api } from "./api";
import { createLinkedTools, toolChanges, type ToolOptions } from "./toolChoices";

const catalog: ToolOptions = {
  macApps: [{ id: "calendar", name: "Calendar", description: "Read events", on: false }],
  sources: [
    { source: "gmail", name: "Gmail", description: "Read subjects", account: { account: "ada@example.com" }, on: true },
    { source: "slack", name: "Slack", description: "Search", account: null, on: false },
  ],
  connectors: [{ id: "c", name: "Work", signedIn: true, on: true }],
  skills: [{ name: "notes", on: false }, { name: "proof", on: true }],
};

test("linked changes include only flipped switches and the account shown on the home Mac", () => {
  const edited = structuredClone(catalog);
  edited.macApps[0].on = true;
  edited.sources[0].on = false;
  edited.sources[1].on = true;
  edited.connectors[0].on = false;
  edited.skills[0].on = true;
  expect(toolChanges(catalog, edited)).toEqual({
    macApps: { calendar: true },
    sources: { gmail: { account: { account: "ada@example.com" }, on: false } },
    connectors: { c: false },
    skills: { notes: true },
  });
  expect(toolChanges(catalog, { ...catalog, skills: [...catalog.skills].reverse() })).toBeUndefined();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test("a late response and edits for one Mac never reach another Mac", async () => {
  let late!: (tools: ToolOptions) => void;
  const fetch = spyOn(api, "linkFamiliarTools").mockImplementation((peer) =>
    peer === "first" ? new Promise((resolve) => { late = resolve; }) : Promise.resolve(catalog));
  const { tools, select, dispose } = createRoot((dispose) => {
    const [peer, select] = createSignal("first");
    return { tools: createLinkedTools(peer), select, dispose };
  });
  try {
    await settle();
    expect(tools.blocked()).toBe(true);
    select("second");
    await settle();
    tools.edit({ ...catalog, skills: [{ name: "notes", on: true }] });
    late({ ...catalog, skills: [] });
    await settle();
    expect(tools.changes()?.skills).toEqual({ notes: true });
    select("third");
    await settle();
    expect(tools.changes()).toBeUndefined();
    select("");
    await settle();
    expect(tools.value()).toBeUndefined();
    expect(tools.blocked()).toBe(false);
    expect(fetch).toHaveBeenCalledTimes(3);
  } finally {
    dispose();
    fetch.mockRestore();
  }
});

test("reconnecting retries failed loads and preserves unsaved switches on the same Mac", async () => {
  const fetch = spyOn(api, "linkFamiliarTools").mockRejectedValueOnce("Offline").mockResolvedValue(catalog);
  const { tools, connect, dispose } = createRoot((dispose) => {
    const [online, connect] = createSignal(false);
    return { tools: createLinkedTools(() => "studio", "f1", online), connect, dispose };
  });
  try {
    await settle();
    expect(fetch).not.toHaveBeenCalled();
    connect(true);
    await settle();
    expect(tools.state()).toMatchObject({ error: "Offline" });
    connect(false);
    await settle();
    connect(true);
    await settle();
    expect(tools.value()).toEqual(catalog);
    tools.edit({ ...catalog, skills: [{ name: "notes", on: true }] });
    connect(false);
    await settle();
    connect(true);
    await settle();
    expect(tools.changes()?.skills).toEqual({ notes: true });
    tools.reload();
    await settle();
    expect(tools.changes()).toBeUndefined();
    expect(fetch).toHaveBeenCalledTimes(3);
  } finally {
    dispose();
    fetch.mockRestore();
  }
});

test("a failed load blocks submission until retry, while old Macs still allow a plain summon", async () => {
  const fetch = spyOn(api, "linkFamiliarTools").mockRejectedValueOnce("Offline").mockResolvedValueOnce(null);
  const { tools, dispose } = createRoot((dispose) => ({ tools: createLinkedTools(() => "studio"), dispose }));
  try {
    await settle();
    expect(tools.blocked()).toBe(true);
    expect(tools.state()).toMatchObject({ error: "Offline" });
    tools.reload();
    await settle();
    expect(tools.blocked()).toBe(false);
    expect(tools.state()).toMatchObject({ unsupported: true });
    expect(tools.changes()).toBeUndefined();
  } finally {
    dispose();
    fetch.mockRestore();
  }
});
