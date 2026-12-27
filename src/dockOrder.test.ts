import { expect, test } from "bun:test";
import { arrange, move } from "./dockOrder";

const ids = (items: { id: string }[]) => items.map((item) => item.id);

test("arrange follows the saved order and keeps unnamed familiars after it, in their own order", () => {
  const items = [{ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }];
  expect(ids(arrange(items, ["c", "a", "gone"]))).toEqual(["c", "a", "b", "d"]);
  expect(ids(arrange(items, []))).toEqual(["a", "b", "c", "d"]);
});

test("move shifts one item to its new slot", () => {
  expect(move(["a", "b", "c"], 0, 2)).toEqual(["b", "c", "a"]);
  expect(move(["a", "b", "c"], 2, 0)).toEqual(["c", "a", "b"]);
  expect(move(["a", "b", "c"], 1, 1)).toEqual(["a", "b", "c"]);
});
