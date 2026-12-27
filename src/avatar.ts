export type OutlineShape =
  | "orbit"
  | "spark"
  | "cloud"
  | "drop"
  | "ears"
  | "classic"
  | "owl"
  | "candle"
  | "tome"
  | "cauldron"
  | "crystal"
  | "bat";
export type FlatShape = "sprout" | "ghost" | "bloom" | "star" | "toadstool" | "frog" | "cactus" | "fox";
export type FeltShape = "pompom" | "yeti" | "bunny" | "bear" | "cyclops" | "gremlin" | "brick" | "lamb";
export type MachineShape = "telly" | "astro" | "toaster" | "walkie" | "handheld" | "alarm" | "rover" | "kettle";
export type Shape = OutlineShape | FlatShape | FeltShape | MachineShape;
export type Eyes = "pill" | "dot" | "slit";

export interface Avatar {
  shape: Shape;
  eyes: Eyes;
  color: string;
}

export interface PartOption<T> {
  value: T;
  label: string;
}

const OUTLINE: PartOption<OutlineShape>[] = [
  { value: "orbit", label: "Orbit" },
  { value: "spark", label: "Spark" },
  { value: "cloud", label: "Cloud" },
  { value: "drop", label: "Drop" },
  { value: "ears", label: "Ears" },
  { value: "classic", label: "Classic" },
  { value: "owl", label: "Owl" },
  { value: "candle", label: "Candle" },
  { value: "tome", label: "Tome" },
  { value: "cauldron", label: "Cauldron" },
  { value: "crystal", label: "Crystal ball" },
  { value: "bat", label: "Bat" },
];

const FLAT: PartOption<FlatShape>[] = [
  { value: "sprout", label: "Sprout" },
  { value: "ghost", label: "Ghost" },
  { value: "bloom", label: "Bloom" },
  { value: "star", label: "Star" },
  { value: "toadstool", label: "Toadstool" },
  { value: "frog", label: "Frog" },
  { value: "cactus", label: "Cactus" },
  { value: "fox", label: "Fox" },
];

const FELT: PartOption<FeltShape>[] = [
  { value: "pompom", label: "Pompom" },
  { value: "yeti", label: "Yeti" },
  { value: "bunny", label: "Bunny" },
  { value: "bear", label: "Bear" },
  { value: "cyclops", label: "Cyclops" },
  { value: "gremlin", label: "Gremlin" },
  { value: "brick", label: "Brick" },
  { value: "lamb", label: "Lamb" },
];

const MACHINES: PartOption<MachineShape>[] = [
  { value: "telly", label: "Telly" },
  { value: "astro", label: "Astro" },
  { value: "toaster", label: "Toaster" },
  { value: "walkie", label: "Walkie-talkie" },
  { value: "handheld", label: "Handheld" },
  { value: "alarm", label: "Alarm clock" },
  { value: "rover", label: "Rover" },
  { value: "kettle", label: "Kettle" },
];

/** The shapes by how they're drawn, in the order the studio lists them. */
export const SHAPE_STYLES: { value: string; label: string; shapes: PartOption<Shape>[] }[] = [
  { value: "outline", label: "Outline", shapes: OUTLINE },
  { value: "flat", label: "Flat", shapes: FLAT },
  { value: "felt", label: "Felt", shapes: FELT },
  { value: "machines", label: "Machines", shapes: MACHINES },
];

export const SHAPES: PartOption<Shape>[] = SHAPE_STYLES.flatMap((style) => style.shapes);

export const EYES: PartOption<Eyes>[] = [
  { value: "pill", label: "Pills" },
  { value: "dot", label: "Dots" },
  { value: "slit", label: "Slits" },
];

export const PALETTE: PartOption<string>[] = [
  { value: "#4c7ef3", label: "Azure" },
  { value: "#6266e8", label: "Indigo" },
  { value: "#8e5bd6", label: "Plum" },
  { value: "#d9577a", label: "Rose" },
  { value: "#e46f4c", label: "Coral" },
  { value: "#dc9a32", label: "Amber" },
  { value: "#2f9e76", label: "Jade" },
  { value: "#2896a6", label: "Teal" },
  { value: "#667180", label: "Slate" },
  { value: "#333945", label: "Graphite" },
]

const pick = <T,>(options: PartOption<T>[]): T => options[Math.floor(Math.random() * options.length)].value;

const BRIGHT = PALETTE.slice(0, 8);

export function randomAvatar(): Avatar {
  return { shape: pick(SHAPES), eyes: pick(EYES), color: pick(BRIGHT) };
}

function channels(hex: string): [number, number, number] {
  const value = parseInt(hex.slice(1), 16);
  return [(value >> 16) & 255, (value >> 8) & 255, value & 255];
}

function toHex([r, g, b]: number[]): string {
  return `#${[r, g, b].map((c) => Math.round(Math.min(255, Math.max(0, c))).toString(16).padStart(2, "0")).join("")}`;
}

export function luminance(hex: string): number {
  const [r, g, b] = channels(hex).map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function inkFor(hex: string): string {
  const onDark = (1.05) / (luminance(hex) + 0.05);
  const onLight = (luminance(hex) + 0.05) / (luminance("#1b1e24") + 0.05);
  return onDark > onLight ? "#ffffff" : "#1b1e24";
}

export function shade(hex: string, amount: number): string {
  const target = amount < 0 ? 0 : 255;
  return toHex(channels(hex).map((c) => c + (target - c) * Math.abs(amount)));
}

export function isHexColor(value: string): boolean {
  return /^#[0-9a-f]{6}$/i.test(value);
}
