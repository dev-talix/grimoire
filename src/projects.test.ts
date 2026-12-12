import { expect, test } from "bun:test";
import type { Agent } from "./api";
import { canJoin, formatSize, incoming, isConflict, type Project, type Transfer } from "./projects";

const transfer = (id: string, status: Transfer["status"], createdAt: number): Transfer => ({
  id,
  projectId: "p",
  fromId: "a",
  toId: "b",
  name: `${id}.md`,
  size: 1,
  note: null,
  status,
  savedAs: null,
  createdAt,
  closedAt: null,
});

const project = (id: string, transfers: Transfer[]): Project => ({ id, name: id, createdAt: 0, members: ["a", "b"], files: [], transfers });

test("lists waiting files across projects, oldest first", () => {
  const list = incoming([project("one", [transfer("late", "waiting", 3), transfer("done", "accepted", 1)]), project("two", [transfer("early", "waiting", 2)])]);
  expect(list.map((i) => [i.project.id, i.transfer.id])).toEqual([
    ["two", "early"],
    ["one", "late"],
  ]);
});

test("only this Mac's tool-using familiars can join", () => {
  const agent = (over: Partial<Agent>) => ({ provider: "claude", host: null, home: null, ...over }) as Agent;
  expect(canJoin(agent({}))).toBe(true);
  expect(canJoin(agent({ host: "me@mini" }))).toBe(false);
  expect(canJoin(agent({ home: { peerId: "p", name: "Mini", online: true } }))).toBe(false);
  expect(canJoin(agent({ provider: "ollama" }))).toBe(false);
});

test("formats sizes and spots overwrite conflicts", () => {
  expect([formatSize(12), formatSize(2048), formatSize(5 * 1024 * 1024)]).toEqual(["12 bytes", "2 KB", "5.0 MB"]);
  expect(isConflict("draft.md already exists. Pick another path, or pass replace: true to overwrite it.")).toBe(true);
  expect(isConflict("That file expired.")).toBe(false);
});
