import { shade, type MachineShape } from "../avatar";
import type { Glyph } from "../glyphs";
import { box, bulb, dot, fill, line, rounded, tones } from "./solid";

// Machines: a solid casing around a dark screen, with lit-up eyes. The phone loads no familiar CSS,
// so a part that only shows in some moods (the kettle's steam) is hidden here, not in machines.css.
const SCREEN = "#15131c";
const lit = (color: string) => shade(color, 0.62);

export const machines: Record<MachineShape, Glyph> = {
  telly: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        `<g class="g-antenna">${line("M31 12L20 1M33 12L45 1", dark, 2.8)}${dot(20, 1, 2.8, light)}${bulb(45, 1, 2.8, light)}</g>` +
        line("M19 53L16 60M45 53L48 60", dark, 4.5) + box(5, 11, 54, 44, 11, base) + box(11, 17, 36, 32, 9, SCREEN) +
        dot(53, 24, 2.7, light) + dot(53, 33, 2.7, light) + line("M51.5 41.5h3M51.5 46h3", dark, 1.8) + line("M12 14.5H26", light, 2, 0.7)
      );
    },
    eyes: { left: 22, right: 36, y: 32, scale: 1.1 },
    eyeColor: lit,
  },
  astro: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        box(1, 22, 9, 17, 4, dark) + box(54, 22, 9, 17, 4, dark) + box(16, 51, 32, 10, 5, dark) + dot(32, 30, 26, base) +
        box(12, 18, 40, 26, 13, SCREEN) + line("M17.5 28Q18 23.5 23 22.5", "#ffffff", 2, 0.5) + line("M21 10.5Q26 7.5 32 7.5", light, 2.4, 0.8)
      );
    },
    eyes: { left: 24.5, right: 39.5, y: 31, scale: 1.1 },
    eyeColor: lit,
  },
  toaster: {
    body: ({ color }) => {
      const { base, dark, pale } = tones(color);
      return (
        `<g class="g-toast">${fill("M18 33V15Q13 12 15 8Q17 4 22 4H42Q47 4 49 8Q51 12 46 15V33Z", dark)}${fill("M21 33V14.5Q17 12 18.5 9.5Q19.5 7 23 7H41Q44.5 7 45.5 9.5Q47 12 43 14.5V33Z", pale)}</g>` +
        box(12, 55, 9, 6, 2.5, dark) + box(43, 55, 9, 6, 2.5, dark) + box(54, 32, 8, 6, 3, dark) +
        fill("M5 34Q5 22 17 22H47Q59 22 59 34V50Q59 57.5 51 57.5H13Q5 57.5 5 50Z", base) + line("M17 26H47", dark) + box(12, 31, 40, 20, 8, SCREEN)
      );
    },
    eyes: { left: 25, right: 39, y: 41, scale: 1 },
    eyeColor: lit,
  },
  walkie: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        `<g class="g-antenna">${box(38, -2, 6, 18, 3, dark)}${bulb(41, 0, 2.7, light)}</g>` +
        box(48, 25, 5, 13, 2, dark) + box(13, 11, 38, 51, 10, base) + box(18, 17, 28, 21, 7, SCREEN) + line("M23 45H41M23 50.5H41M23 56H41", dark)
      );
    },
    eyes: { left: 26, right: 38, y: 27, scale: 0.95 },
    eyeColor: lit,
  },
  handheld: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        box(12, 9, 11, 7, 3, dark) + box(41, 9, 11, 7, 3, dark) +
        fill("M15 13H49Q62 13 63 27L64 47Q64 55 57 55Q52 55 49 50H15Q12 55 7 55Q0 55 0 47L1 27Q2 13 15 13Z", base) +
        box(17, 18, 30, 27, 7, SCREEN) + line("M9 26V34M5 30H13", light, 3.4) + bulb(55.5, 26.5, 2.7, light) + dot(55.5, 34, 2.7, light)
      );
    },
    eyes: { left: 26, right: 38, y: 32, scale: 1 },
    eyeColor: lit,
  },
  alarm: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        line("M16 53L11 60M48 53L53 60", dark, 4.6) +
        `<g class="g-bells">${line("M32 13V5M27.5 4H36.5", dark, 3)}${fill("M8 22A11 11 0 0 1 24 7ZM56 22A11 11 0 0 0 40 7Z", dark)}</g>` +
        dot(32, 35, 24.5, base) + dot(32, 35, 18.5, SCREEN) + line("M32 19.5V22M32 48V50.5M16.5 35H19M45 35H47.5", light, 1.8, 0.7)
      );
    },
    eyes: { left: 25, right: 39, y: 35, scale: 1.05 },
    eyeColor: lit,
  },
  rover: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        box(27, 28, 10, 10, 2, dark) + box(5, 5, 54, 28, 10, base) + box(11, 10, 42, 18, 8, SCREEN) + line("M13 7.5H24", light, 1.8, 0.7) +
        box(13, 35, 38, 14, 5, base) + bulb(20, 42, 2.4, light) + line("M27 42H45", dark, 2.4) +
        box(5, 46, 54, 15, 7.5, dark) + [14, 26, 38, 50].map((x) => dot(x, 53.5, 4, light)).join("")
      );
    },
    eyes: { left: 24, right: 40, y: 19, scale: 1.05 },
    eyeColor: lit,
  },
  kettle: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        `<g class="g-kettle-steam" opacity="0">${line("M58 17Q55 14 58 11T58 5", dark, 2.4)}</g>` +
        line("M17 22C15 -2 47 -2 45 22", dark, 4.6) + dot(31, 14.5, 3.4, light) + rounded("M47 40L56.5 26H60L55.5 40L49 50Z", dark, 3.5) +
        fill("M31 17C46 17 53 28 53 42V51Q53 60 44 60H18Q9 60 9 51V42C9 28 16 17 31 17Z", base) + box(14, 32, 34, 20, 8.5, SCREEN) +
        line("M17.5 26.5Q21 22.5 26 21.5", light, 2.4, 0.8)
      );
    },
    eyes: { left: 24, right: 38, y: 42, scale: 1 },
    eyeColor: lit,
  },
};
