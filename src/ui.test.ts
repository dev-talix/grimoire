import { describe, expect, test } from "bun:test";
import { rovingRadioKey } from "./roving";

const keyEvent = (key: string, mods: Partial<Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey">> = {}) => {
  let prevented = false;
  return {
    event: {
      key,
      metaKey: false,
      ctrlKey: false,
      altKey: false,
      ...mods,
      preventDefault: () => {
        prevented = true;
      },
    } as KeyboardEvent,
    wasPrevented: () => prevented,
  };
};

describe("rovingRadioKey", () => {
  test("moves selection on unmodified navigation keys and focuses custom selectors", () => {
    const picked: number[] = [];
    const focused: number[] = [];
    const fakeGroup = {
      querySelectorAll: (sel: string) =>
        sel.includes('input[type="color"]')
          ? [0, 1, 2, 3].map((i) => ({ focus: () => focused.push(i) }))
          : [],
    } as unknown as HTMLElement;

    const left = keyEvent("ArrowLeft");
    rovingRadioKey(left.event, 3, 4, (n) => picked.push(n), fakeGroup, '[role="radio"], input[type="color"]');
    expect(picked).toEqual([2]);
    expect(focused).toEqual([2]);
    expect(left.wasPrevented()).toBe(true);

    const home = keyEvent("Home");
    rovingRadioKey(home.event, 3, 4, (n) => picked.push(n), undefined);
    expect(picked).toEqual([2, 0]);
  });

  test("ignores Cmd, Ctrl, and Alt modified arrow keys for radios and color inputs", () => {
    const picked: number[] = [];
    for (const selector of ['[role="radio"], [role="menuitemradio"]', '[role="radio"], input[type="color"]']) {
      for (const mods of [{ metaKey: true }, { ctrlKey: true }, { altKey: true }]) {
        const ev = keyEvent("ArrowLeft", mods);
        rovingRadioKey(ev.event, 3, 4, (n) => picked.push(n), undefined, selector);
        expect(ev.wasPrevented()).toBe(false);
      }
    }
    expect(picked).toEqual([]);
  });
});
