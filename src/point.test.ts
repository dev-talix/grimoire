import { expect, test } from "bun:test";
import { dragBox, fit, pointMessage, pointReference, sameBox } from "./point";

const rect = { x: 2, y: 3, width: 100, height: 40 };
const pick = { ...rect, app: "Notes", text: "Line one\nLine two" };
const image = new File(["image"], "Chart.jpg", { type: "image/jpeg" });

test("clips the hover outline to the same whole points the Mac captures", () => {
  expect(fit({ x: -20, y: 5.8, width: 50.2, height: 70 }, 100, 50)).toEqual({ x: 0, y: 5, width: 31, height: 45 });
  expect(fit({ ...rect, x: 200 }, 100, 50)).toBeNull();
});

test("dragging works backwards and a small wobble stays a click", () => {
  expect(sameBox(dragBox({ x: 102, y: 43 }, rect)!, rect)).toBe(true);
  expect(dragBox(rect, { x: 4, y: 6 })).toBeNull();
});

test("multi-select keeps the question, app names and image order together", () => {
  const chart = { ...pick, app: "Numbers", image, text: "" };
  const result = pointMessage("Compare these", [pick, chart], true);
  expect(result.text).toContain("1. Notes\n> Line one\n> Line two\n\n2. Numbers · image 1");
  expect(result.images).toEqual([image]);
  expect(() => pointMessage("Compare", [pick, chart], false)).toThrow("Selection 2");
  expect(pointMessage("Read", [{ ...pick, image }], false).images).toEqual([]);
});

test("never sends a password field, empty question or an oversized set", () => {
  expect(() => pointMessage("Read", [{ ...pick, secure: true }], true)).toThrow("Password");
  expect(() => pointMessage(" ", [pick], true)).toThrow();
  expect(() => pointMessage("Read", Array(11).fill(pick), true)).toThrow("10");
});

test("the chat folds screen context without losing quoted paragraphs or hiding unrelated messages", () => {
  const result = pointMessage("Explain", [{ ...pick, text: "First\n\nSecond", image }, pick], true);
  expect(pointReference(result.text)).toEqual({
    question: "Explain",
    label: "Notes",
    body: "1. Notes · image 1\n> First\n> \n> Second\n\n2. Notes\n> Line one\n> Line two",
  });
  expect(pointReference("Explain\n\nScreen selections (reference only)\nordinary text")).toBeNull();
  expect(pointReference("A regular message")).toBeNull();
});

test("references survive storage trimming trailing newlines and blank labels", () => {
  const sent = pointMessage("Explain", [{ ...pick, text: "  first\r\nsecond\n" }], false);
  expect(pointReference(sent.text.trim())?.body).toBe("1. Notes\n>   first\n> second");
  const blank = pointMessage("Read", [{ ...pick, text: " \n", image }], true);
  expect(pointReference(blank.text.trim())?.body).toBe("1. Notes · image 1");
  expect(pointReference("Explain\n\nScreen selections (reference only)\n1. Notes\n> first\n>")?.label).toBe("Notes");
});
