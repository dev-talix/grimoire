import { shade } from "../avatar";

// Fur is short strokes along and inside an outline, drawn as plain paths. An SVG blur or turbulence
// filter would look similar but has to be redrawn on every frame a familiar moves.

type Point = [number, number];

/** Strands grouped by tone, as path data. The color is added when drawn, so every color shares them. */
interface Fur {
  edge: string;
  edgeLit: string;
  edgeShaded: string;
  lit: string;
  shaded: string;
}

/** Points along a closed outline made of absolute M, L, C and Z commands. */
export function outlinePoints(d: string): Point[] {
  const points: Point[] = [];
  for (const [, command, args] of d.matchAll(/([A-Za-z])([^A-Za-z]*)/g)) {
    const n = (args.match(/-?[\d.]+/g) ?? []).map(Number);
    if (command === "M" || command === "L") {
      for (let i = 0; i < n.length; i += 2) points.push([n[i], n[i + 1]]);
    } else if (command === "C") {
      for (let i = 0; i < n.length; i += 6) {
        const [x0, y0] = points[points.length - 1];
        const [x1, y1, x2, y2, x3, y3] = n.slice(i, i + 6);
        for (let step = 1; step <= 16; step++) {
          const t = step / 16;
          const u = 1 - t;
          const [a, b, c, e] = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
          points.push([a * x0 + b * x1 + c * x2 + e * x3, a * y0 + b * y1 + c * y2 + e * y3]);
        }
      }
    } else if (command !== "Z") {
      throw new Error(`Fur outlines can't use the ${command} command`);
    }
  }
  return points;
}

function contains(outline: Point[], x: number, y: number): boolean {
  let inside = false;
  for (let i = 0, j = outline.length - 1; i < outline.length; j = i++) {
    const [xi, yi] = outline[i];
    const [xj, yj] = outline[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}

/** The same numbers every time for an outline, so a familiar's fur never changes between draws. */
function seeded(d: string): () => number {
  let state = [...d].reduce((hash, char) => Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0, 2166136261);
  return () => (state = (Math.imul(state, 1664525) + 1013904223) >>> 0) / 2 ** 32;
}

const at = (n: number) => n.toFixed(1);

function grow(d: string, detail: boolean): Fur {
  const random = seeded(d);
  const outline = outlinePoints(d);
  const fur: Fur = { edge: "", edgeLit: "", edgeShaded: "", lit: "", shaded: "" };
  const gap = detail ? 0.75 : 2.2;

  let next = 0;
  for (let i = 0; i < outline.length; i++) {
    const [ax, ay] = outline[i];
    const [bx, by] = outline[(i + 1) % outline.length];
    const length = Math.hypot(bx - ax, by - ay);
    if (!length) continue;
    const [tx, ty] = [(bx - ax) / length, (by - ay) / length];
    const outward = contains(outline, (ax + bx) / 2 - ty * 0.1, (ay + by) / 2 + tx * 0.1) ? -1 : 1;
    const [nx, ny] = [-ty * outward, tx * outward];
    for (; next < length; next += gap) {
      const [x, y] = [ax + tx * next, ay + ty * next];
      const reach = 0.9 + random() * 1.7;
      const lean = (random() - 0.5) * 2.4;
      const strand = `M${at(x - nx)} ${at(y - ny)}L${at(x + nx * reach + tx * lean)} ${at(y + ny * reach + ty * lean)}`;
      if (random() < 0.58) fur.edge += strand;
      else if (y + (random() - 0.5) * 26 < 32) fur.edgeLit += strand;
      else fur.edgeShaded += strand;
    }
    next -= length;
  }
  if (!detail) return fur;

  const xs = outline.map(([x]) => x);
  const ys = outline.map(([, y]) => y);
  const [left, top] = [Math.min(...xs), Math.min(...ys)];
  const [width, height] = [Math.max(...xs) - left, Math.max(...ys) - top];
  const swirl = random() * 6;
  for (let i = 0; i < (width * height) / 4.2; i++) {
    const [u, v] = [random(), random()];
    const [x, y] = [left + u * width, top + v * height];
    if (!contains(outline, x, y)) continue;
    const angle = Math.sin(x * 0.16 + swirl) * 1.3 + Math.cos(y * 0.19) * 1.3 + random() * 1.2;
    const reach = 1.4 + random() * 1.8;
    const strand = `M${at(x)} ${at(y)}l${at(Math.cos(angle) * reach)} ${at(Math.sin(angle) * reach)}`;
    // Light falls from the top left.
    if (v + u * 0.35 + (random() - 0.5) * 0.9 < 0.62) fur.lit += strand;
    else fur.shaded += strand;
  }
  return fur;
}

const grown = new Map<string, Fur>();

/** A furry patch in one color. `detail` adds the strands inside the outline, which are lost below about 40px. */
export function furry(d: string, color: string, detail: boolean): string {
  const key = `${detail}:${d}`;
  let fur = grown.get(key);
  if (!fur) grown.set(key, (fur = grow(d, detail)));
  const strands = (path: string, tone: string, opacity: number, width: number) =>
    path && `<path d="${path}" stroke="${tone}" stroke-opacity="${opacity}" stroke-width="${width}" stroke-linecap="round" fill="none"/>`;
  const lit = shade(color, 0.3);
  const shaded = shade(color, -0.24);
  return (
    `<path d="${d}" fill="${color}"/>` +
    strands(fur.edge, color, 1, 0.9) + strands(fur.edgeLit, lit, 0.9, 0.8) + strands(fur.edgeShaded, shaded, 0.9, 0.8) +
    strands(fur.lit, lit, 0.5, 0.75) + strands(fur.shaded, shaded, 0.5, 0.75)
  );
}
