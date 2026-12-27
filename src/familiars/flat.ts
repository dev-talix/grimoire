import type { FlatShape } from "../avatar";
import type { Glyph } from "../glyphs";
import { box, dot, fill, INK, inkOn, line, mirrored, oval, ring, rounded, tones } from "./solid";

// Flat shapes: one solid color, a silhouette that still reads at 14px, and dark eyes.
export const flat: Record<FlatShape, Glyph> = {
  sprout: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        `<g class="g-antenna">${line("M32 21V12", dark, 3)}${fill("M32 13C32 5 38 0 47 1C47 9 41 14 32 13Z", light)}${fill("M32 15C31 9 26 6 18 7C19 13 25 17 32 15Z", light)}</g>` +
        fill("M32 18C47 18 57 27 57 40C57 53 46 60 32 60C18 60 7 53 7 40C7 27 17 18 32 18Z", base)
      );
    },
    eyes: { left: 24, right: 40, y: 39, scale: 1.2 },
    eyeColor: inkOn,
  },
  ghost: {
    body: ({ color }) => {
      const { base, dark } = tones(color);
      return (
        fill("M32 4C46 4 55 15 55 30V55C55 59 50.5 60 47.3 56.5C44.5 53.4 42.2 53.4 39.7 56.5C36 61 28 61 24.3 56.5C21.8 53.4 19.5 53.4 16.7 56.5C13.5 60 9 59 9 55V30C9 15 18 4 32 4Z", base) +
        oval(32, 40, 3, 3.8, dark)
      );
    },
    eyes: { left: 24, right: 40, y: 28, scale: 1.3 },
    eyeColor: inkOn,
  },
  bloom: {
    body: ({ color }) => {
      const { base, light } = tones(color);
      return `<g class="g-petals">${ring(8, 32, 32, 19, 10.6, base)}</g>${dot(32, 32, 15.5, light)}`;
    },
    eyes: { left: 26, right: 38, y: 32, scale: 1 },
    eyeColor: () => INK,
  },
  star: {
    body: ({ color }) =>
      rounded("M32 10.5L39.94 23.58 54.83 27.08 44.84 38.67 46.11 53.92 32 48 17.89 53.92 19.16 38.67 9.17 27.08 24.06 23.58Z", color, 11),
    eyes: { left: 25.5, right: 38.5, y: 35, scale: 1.1 },
    eyeColor: inkOn,
  },
  toadstool: {
    body: ({ color }) => {
      const { base, light, pale } = tones(color);
      return (
        fill("M20 34H44L46 53Q46.5 60 40 60H24Q17.5 60 18 53Z", pale) +
        fill("M5 33C5 15 17 5 32 5C47 5 59 15 59 33C59 38 55 40.5 50 40.5H14C9 40.5 5 38 5 33Z", base) +
        dot(20, 23, 5, light) + dot(36, 15, 3.6, light) + dot(46, 28, 4.4, light)
      );
    },
    eyes: { left: 27, right: 37, y: 49, scale: 0.85 },
    eyeColor: () => INK,
  },
  frog: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        dot(17.5, 20, 11.5, base) + dot(46.5, 20, 11.5, base) + oval(32, 40, 28, 19.5, base) +
        fill("M13 50Q32 42 51 50Q44 59.5 32 59.5Q20 59.5 13 50Z", light) +
        line("M21 37.5Q32 44 43 37.5", dark, 3)
      );
    },
    eyes: { left: 17.5, right: 46.5, y: 20, scale: 1.05 },
    eyeColor: inkOn,
  },
  cactus: {
    body: ({ color }) => {
      const { base, dark, light } = tones(color);
      return (
        line("M20 43H15Q9 43 9 37V30", base, 9.5) + line("M44 38H49Q55 38 55 32V24", base, 9.5) + box(18, 6, 28, 54, 14, base) +
        `<g class="g-antenna">${ring(5, 32, 5, 4, 3.3, light)}${dot(32, 5, 2.4, dark)}</g>` +
        line("M26 41v4M38 41v4M32 48v4", dark, 2.4)
      );
    },
    eyes: { left: 26.5, right: 37.5, y: 27, scale: 1 },
    eyeColor: inkOn,
  },
  fox: {
    body: ({ color }) => {
      const { base, dark, pale } = tones(color);
      return (
        rounded("M9 9L24 21H40L55 9C58 24 57 35 51 44C46 51 39 56 32 57C25 56 18 51 13 44C7 35 6 24 9 9Z", base, 5) +
        mirrored(fill("M11 13L20 22.5L11.5 28Q10 20 11 13Z", dark)) +
        fill("M7.5 39C18 37 28 43 32 53C36 43 46 37 56.5 39C52 51 41 59.5 32 59.5C23 59.5 12 51 7.5 39Z", pale) +
        oval(32, 55, 4, 3, INK)
      );
    },
    eyes: { left: 22.5, right: 41.5, y: 33, scale: 1.05 },
    eyeColor: inkOn,
  },
};
