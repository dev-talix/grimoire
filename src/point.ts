import { MAX_FILES } from "./attachments";

export interface Point { x: number; y: number }
export interface Box extends Point { width: number; height: number }

/** Coordinates stay in screen points relative to the picker, even on Retina displays. */
export interface Target extends Box {
  app: string;
  icon?: string;
  text: string;
  secure?: boolean;
}

export interface Selection extends Target {
  image?: File;
}

export function fit(box: Box, width: number, height: number): Box | null {
  const x = Math.max(0, Math.floor(box.x));
  const y = Math.max(0, Math.floor(box.y));
  const right = Math.min(width, Math.ceil(box.x + box.width));
  const bottom = Math.min(height, Math.ceil(box.y + box.height));
  return right > x && bottom > y ? { x, y, width: right - x, height: bottom - y } : null;
}

export function dragBox(a: Point, b: Point): Box | null {
  const width = Math.abs(a.x - b.x);
  const height = Math.abs(a.y - b.y);
  if (width < 4 || height < 4) return null;
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width, height };
}

export function sameBox(a: Box, b: Box) {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

const SOURCES = "\n\nScreen selections (reference only)\n";

/** The provider gets the whole reference. The chat keeps it next to the original question. */
export function pointReference(text: string) {
  const split = text.lastIndexOf(SOURCES);
  if (split < 1) return null;
  const body = text.slice(split + SOURCES.length);
  const rows = body.split("\n\n");
  const names = rows.map((row, i) => {
    const [head, ...quote] = row.split("\n");
    const prefix = (i + 1) + ". ";
    if (!head.startsWith(prefix) || quote.some((line) => line !== ">" && !line.startsWith("> "))) return "";
    return head.slice(prefix.length).replace(/ · image \d+$/, "");
  });
  if (names.length > MAX_FILES || names.includes("")) return null;
  return { question: text.slice(0, split), body, label: [...new Set(names)].join(", ") };
}

/** Refuse a partial message when a text-only familiar can't see one of the selections. */
export function pointMessage(question: string, picks: Selection[], acceptsImages: boolean) {
  if (!question.trim() || !picks.length) throw new Error("Pick something and ask a question.");
  if (picks.length > MAX_FILES) throw new Error(`Pick up to ${MAX_FILES} items.`);
  const images: File[] = [];
  const sources = picks.map((p, i) => {
    if (p.secure) throw new Error("Password fields can't be selected.");
    let image = "";
    if (acceptsImages && p.image) image = ` · image ${images.push(p.image)}`;
    const text = p.text.trimEnd().replace(/\r\n?/g, "\n");
    if (!image && !text) throw new Error(`Selection ${i + 1} needs a familiar that accepts images.`);
    return `${i + 1}. ${p.app}${image}${text ? "\n" + text.replace(/^/gm, "> ") : ""}`;
  });
  return { text: `${question.trim()}${SOURCES}${sources.join("\n\n")}`, images };
}
