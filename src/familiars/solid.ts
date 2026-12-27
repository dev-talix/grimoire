import { luminance, shade } from "../avatar";

// Helpers for the shapes drawn in solid color instead of outlines (flat, felt, machines).
export const INK = "#17141d";
export const CREAM = "#fff6e4";

/** Eyes and mouths drawn straight on the body: dark, unless the body is nearly black. */
export const inkOn = (color: string) => (luminance(color) < 0.08 ? CREAM : INK);

/** The body color and the shades around it, from darkest to palest. */
export const tones = (color: string) => ({
  base: color,
  dark: shade(color, -0.3),
  light: shade(color, 0.42),
  pale: shade(color, 0.78),
});

export const fill = (d: string, color: string) => `<path d="${d}" fill="${color}"/>`;

export const line = (d: string, color: string, width = 2.6, opacity = 1) =>
  `<path d="${d}" stroke="${color}" stroke-width="${width}" stroke-opacity="${opacity}" stroke-linecap="round" stroke-linejoin="round" fill="none"/>`;

/** A filled path whose corners are rounded by a stroke of the same color. */
export const rounded = (d: string, color: string, width: number) =>
  `<path d="${d}" fill="${color}" stroke="${color}" stroke-width="${width}" stroke-linejoin="round"/>`;

export const dot = (x: number, y: number, r: number, color: string) => `<circle cx="${x}" cy="${y}" r="${r}" fill="${color}"/>`;

export const bulb = (x: number, y: number, r: number, color: string) =>
  `<circle class="g-bulb" cx="${x}" cy="${y}" r="${r}" fill="${color}"/>`;

export const oval = (x: number, y: number, rx: number, ry: number, color: string) =>
  `<ellipse cx="${x}" cy="${y}" rx="${rx}" ry="${ry}" fill="${color}"/>`;

export const box = (x: number, y: number, w: number, h: number, r: number, color: string) =>
  `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${color}"/>`;

/** `count` dots evenly spaced on a circle, starting at the top. */
export const ring = (count: number, x: number, y: number, radius: number, r: number, color: string) =>
  Array.from({ length: count }, (_, i) => {
    const angle = (i / count) * 2 * Math.PI - Math.PI / 2;
    return dot(+(x + Math.cos(angle) * radius).toFixed(2), +(y + Math.sin(angle) * radius).toFixed(2), r, color);
  }).join("");

export const mirrored = (markup: string) => `${markup}<g transform="matrix(-1 0 0 1 64 0)">${markup}</g>`;
