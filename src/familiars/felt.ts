import type { FeltShape } from "../avatar";
import type { Glyph } from "../glyphs";
import type { GlyphStyle } from "../strokes";
import { furry } from "./fur";
import { CREAM, fill, INK, inkOn, line, mirrored, oval, tones } from "./solid";

// Felt shapes: furry patches with googly eyes.
const HORN = "#e3c99a";

const round = (x: number, y: number, rx: number, ry = rx) => {
  const [kx, ky] = [rx * 0.5523, ry * 0.5523];
  return `M${x} ${y - ry}C${x + kx} ${y - ry} ${x + rx} ${y - ky} ${x + rx} ${y}C${x + rx} ${y + ky} ${x + kx} ${y + ry} ${x} ${y + ry}C${x - kx} ${y + ry} ${x - rx} ${y + ky} ${x - rx} ${y}C${x - rx} ${y - ky} ${x - kx} ${y - ry} ${x} ${y - ry}Z`;
};

const plush = (eyes: Glyph["eyes"], draw: (t: ReturnType<typeof tones> & { ink: string }, patch: (d: string, color: string) => string) => string): Glyph => ({
  body: ({ color, detail }: GlyphStyle) => draw({ ...tones(color), ink: inkOn(color) }, (d, tone) => furry(d, tone, detail)),
  eyes,
  eyeColor: () => CREAM,
  googly: true,
});

export const felts: Record<FeltShape, Glyph> = {
  pompom: plush({ left: 24.5, right: 39.5, y: 31, scale: 1.1 }, ({ base, dark }, patch) =>
    patch(round(23, 58, 6.5, 4), dark) + patch(round(41, 58, 6.5, 4), dark) + patch(round(32, 32, 25, 24.5), base),
  ),
  yeti: plush({ left: 24.5, right: 39.5, y: 30, scale: 1.05 }, ({ base, ink }, patch) =>
    mirrored(fill("M18 20C10 18 5 11 6 2C13 3 20 8 24 15Z", HORN)) +
    patch("M32 9C47 9 55 21 55 38C55 53 47 60 32 60C17 60 9 53 9 38C9 21 17 9 32 9Z", base) +
    line("M24 44Q32 48.5 40 44", ink, 2.4) +
    fill("M27.5 45.5L30 51L32.3 46.6ZM36.5 45.5L34 51L31.7 46.6Z", CREAM),
  ),
  bunny: plush({ left: 24, right: 40, y: 38, scale: 0.95 }, ({ base, light, ink }, patch) =>
    `<g class="g-ear-l">${patch("M25 28C15 24 11 8 15 1C22 0 30 12 30 27Z", base)}${patch("M24 24C19 19 16 10 17 5.5C21 8 26 16 26.5 24Z", light)}</g>` +
    `<g class="g-ear-r">${patch("M39 28C49 24 53 8 49 1C42 0 34 12 34 27Z", base)}${patch("M40 24C45 19 48 10 47 5.5C43 8 38 16 37.5 24Z", light)}</g>` +
    patch(round(32, 41, 22, 19), base) +
    fill("M29.5 45.5h5q1 0 .3 1l-2 2.3q-.8 .8-1.6 0l-2-2.3q-.7-1 .3-1z", ink),
  ),
  bear: plush({ left: 22, right: 42, y: 32, scale: 0.95 }, ({ base, light }, patch) =>
    patch(round(13, 16, 9.5), base) + patch(round(51, 16, 9.5), base) +
    patch(round(13, 16, 4.6), light) + patch(round(51, 16, 4.6), light) +
    patch(round(32, 36, 26, 23.5), base) + patch(round(32, 46.5, 10.5, 8), light) +
    oval(32, 43, 4.2, 3, INK) + line("M32 45.5V49", INK, 1.8),
  ),
  cyclops: plush({ left: 32, right: 32, y: 29, scale: 1.9 }, ({ base, dark, light, ink }, patch) =>
    `<g class="g-antenna">${line("M25 14L20 4M39 14L44 4", dark, 2.4)}${patch(round(19, 2.5, 4), light)}${patch(round(45, 2.5, 4), light)}</g>` +
    patch("M32 10C46 10 51 19 52 31C53 42 58 47 56 54C54 60 45 60 32 60C19 60 10 60 8 54C6 47 11 42 12 31C13 19 18 10 32 10Z", base) +
    line("M27 50Q32 53 37 50", ink, 2.4),
  ),
  gremlin: plush({ left: 25, right: 39, y: 34, scale: 0.95 }, ({ base, ink }, patch) =>
    patch("M32 5C36 5 39 8 42 13L58 45C62 54 58 59 50 59L14 59C6 59 2 54 6 45L22 13C25 8 28 5 32 5Z", base) +
    line("M21 49H43", ink, 2.4) +
    fill("M23.5 49L26.2 43.5L29 49ZM35 49L37.8 43.5L40.5 49Z", CREAM),
  ),
  brick: plush({ left: 23, right: 41, y: 33, scale: 1.1 }, ({ base, dark }, patch) =>
    patch(round(6, 40, 5, 7), dark) + patch(round(58, 40, 5, 7), dark) +
    patch(round(22, 58.5, 6, 3.5), dark) + patch(round(42, 58.5, 6, 3.5), dark) +
    patch("M20 12L44 12C50 12 55 17 55 23L55 47C55 53 50 58 44 58L20 58C14 58 9 53 9 47L9 23C9 17 14 12 20 12Z", base) +
    `<g class="g-antenna">${line("M32 13Q31 6 26 4M32 13Q33 6 32 1M33 13Q34 7 39 5", dark, 2.2)}</g>`,
  ),
  lamb: plush({ left: 26, right: 38, y: 37, scale: 0.8 }, ({ base, dark, light, ink }, patch) =>
    [[18, 20], [32, 13], [46, 20], [52, 34], [46, 48], [32, 53], [18, 48], [12, 34]].map(([x, y]) => patch(round(x, y, 10.5), light)).join("") +
    patch(round(32, 34, 18), light) +
    patch("M16 31C9 29 5 31 4 36C7 40 12 40 18 37Z", dark) + patch("M48 31C55 29 59 31 60 36C57 40 52 40 46 37Z", dark) +
    patch("M32 23C42 23 46 29 45 38C44 48 39 52 32 52C25 52 20 48 19 38C18 29 22 23 32 23Z", base) +
    line("M29.5 46L32 47.5L34.5 46", ink, 1.8),
  ),
};
