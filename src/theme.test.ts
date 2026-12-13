import { expect, test } from "bun:test";
import fs from "node:fs";
import path from "node:path";
import { contrast, dangerInk, mix, mixSrgb, modesOf, palette, pickTokens, ROLES, themeCss, type ThemeFile } from "./theme";

const both: ThemeFile = {
  name: "Both",
  variants: { dark: { canvas: "#1b1922", accent: "#9b7bff" }, light: { canvas: "#f7f5fa", accent: "#6a48e0" } },
};

test("mixing returns the ends at 0 and 1", () => {
  expect(mix("#102030", "#ffffff", 0)).toBe("#102030");
  expect(mix("#102030", "#ffffff", 1)).toBe("#ffffff");
});

test("a palette derives every role and keeps the theme's own colors", () => {
  const theme: ThemeFile = { ...both, colors: { sidebar: "#000000" } };
  const dark = palette(theme, "dark");
  for (const role of ROLES) expect(dark[role]).toMatch(/^#[0-9a-f]{6}$/);
  expect(dark.sidebar).toBe("#000000");
  expect(dark.canvas).toBe("#1b1922");
  // Derived text stays readable on the background in both appearances.
  expect(contrast(dark.text, dark.canvas)).toBeGreaterThan(12);
  const light = palette(theme, "light");
  expect(contrast(light.text, light.canvas)).toBeGreaterThan(12);
  expect(contrast(light.textMuted, light.canvas)).toBeGreaterThan(4.5);
});

test("text on the accent picks whichever of dark or white reads better", () => {
  const onGold = palette({ name: "Gold", colors: { canvas: "#1b1914", accent: "#e2b84f" } }, "dark").accentForeground;
  const onBlue = palette({ name: "Blue", colors: { canvas: "#f4f5fc", accent: "#2f3fc4" } }, "light").accentForeground;
  expect(onBlue).toBe("#ffffff");
  expect(contrast(onGold, "#e2b84f")).toBeGreaterThan(7);
});

test("a theme with one appearance always uses it", () => {
  const night: ThemeFile = { name: "Night", variants: { dark: { canvas: "#000000", accent: "#8a7fe8" } }, css: ".x{}" };
  expect(modesOf(night)).toEqual(["dark"]);
  const css = themeCss(night);
  expect(css).not.toContain("prefers-color-scheme");
  expect(css).toContain("color-scheme:dark");
  expect(css.endsWith(".x{}")).toBe(true);
  expect(modesOf(both)).toEqual(["dark", "light"]);
  expect(themeCss(both)).toContain("prefers-color-scheme: dark");
});

test("sRGB mixing matches CSS color-mix and single-appearance themes derive danger-ink and pick tokens", () => {
  const srgbTint = mixSrgb("#fdfcfe", "#bb3724", 0.15);
  expect(contrast("#bb3724", srgbTint)).toBeLessThan(4.5);
  expect(dangerInk("#f08d7a")).toBe("#1a0605");
  expect(dangerInk("#b83724")).toBe("#ffffff");
  const darkOnly: ThemeFile = { name: "Nocturne", variants: { dark: { canvas: "#16141c", accent: "#9b7bff" } } };
  const css = themeCss(darkOnly);
  expect(css).toContain("--danger-ink:#1a0605");
  expect(css).toContain("--accent-pick-bg:rgb(255 255 255 / 0.42)");
  const darkPalette = palette(darkOnly, "dark");
  const aPick = pickTokens(darkPalette.accent, darkPalette.accentForeground);
  expect(contrast(aPick.ink, aPick.bgHex)).toBeGreaterThanOrEqual(4.5);
});

test("every built-in theme clears WCAG AA across all rendered contrast checks", () => {
  const dir = path.resolve(import.meta.dir, "../src-tauri/themes");
  const files = fs.readdirSync(dir).filter((f) => f.endsWith(".json")).sort();
  expect(files.length).toBeGreaterThan(0);
  for (const file of files) {
    const theme = JSON.parse(fs.readFileSync(path.join(dir, file), "utf8")) as ThemeFile;
    for (const mode of modesOf(theme)) {
      const c = palette(theme, mode);
      const dInk = dangerInk(c.danger);
      const aPick = pickTokens(c.accent, c.accentForeground);
      const dPick = pickTokens(c.danger, dInk);
      const ratios: Record<string, number> = {
        text: Math.min(contrast(c.text, c.canvas), contrast(c.text, c.surface)),
        sidebar: Math.min(contrast(c.text, c.sidebar), contrast(c.textMuted, c.sidebar)),
        activeRow: contrast(c.textMuted, mixSrgb(c.canvas, c.accent, 0.12)),
        messages: contrast(c.text, c.userBubble),
        secondary: contrast(c.textMuted, c.surface),
        hints: contrast(c.textFaint, c.surface),
        accentLinks: Math.min(contrast(c.accent, c.canvas), contrast(c.accent, c.surface)),
        tintedAccent: contrast(mixSrgb(c.text, c.accent, 0.58), mixSrgb(c.surface, c.accent, 0.08)),
        buttons: Math.min(contrast(c.accentForeground, c.accent), contrast(dInk, c.danger)),
        buttonBadges: Math.min(contrast(aPick.ink, aPick.bgHex), contrast(dPick.ink, dPick.bgHex)),
        errorBox: contrast(c.danger, c.dangerSurface),
        statusBadges: Math.min(
          contrast(c.success, mixSrgb(c.surface, c.success, 0.15)),
          contrast(c.warning, mixSrgb(c.surface, c.warning, 0.15)),
          contrast(c.danger, mixSrgb(c.surface, c.danger, 0.15)),
        ),
      };
      for (const [check, ratio] of Object.entries(ratios)) {
        expect(ratio, `${file} (${mode}) ${check}: ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);
      }
    }
  }
});
