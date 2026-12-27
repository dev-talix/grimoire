import { expect, test } from "bun:test";
import { furry, outlinePoints } from "./fur";

const SQUARE = "M10 10L50 10L50 50L10 50Z";

test("an outline follows its lines and curves", () => {
  expect(outlinePoints(SQUARE)).toEqual([[10, 10], [50, 10], [50, 50], [10, 50]]);
  const curve = outlinePoints("M0 0C0 10 20 10 20 0Z");
  expect(curve.at(-1)).toEqual([20, 0]);
  expect(Math.max(...curve.map(([, y]) => y))).toBeCloseTo(7.5);
  expect(() => outlinePoints("M0 0A5 5 0 0 1 10 0Z")).toThrow("A command");
});

test("fur is the same on every draw, stays near its outline, and drops its inner strands when small", () => {
  const large = furry(SQUARE, "#2f9e76", true);
  expect(furry(SQUARE, "#2f9e76", true)).toBe(large);
  expect(furry(SQUARE, "#2f9e76", false).length).toBeLessThan(large.length / 3);
  for (const [, x, y] of large.matchAll(/[ML](-?[\d.]+) (-?[\d.]+)/g)) {
    expect(Math.min(+x, +y)).toBeGreaterThan(6);
    expect(Math.max(+x, +y)).toBeLessThan(54);
  }
});
