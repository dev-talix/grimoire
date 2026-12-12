import { Lexer, type Tokens } from "marked";

/** A file a familiar made in its workspace, as `list_outputs` finds it. */
export type OutputKind = "image" | "video" | "audio" | "page" | "markdown" | "table";

export interface Output {
  /** Inside the workspace, with `/` between folders. */
  path: string;
  name: string;
  kind: OutputKind;
  size: number;
}

/** The types the backend serves. It checks each path again, so this only picks what to ask about. */
const OUTPUT_FILE = /\.(png|jpe?g|gif|webp|svg|mp4|m4v|mov|webm|mp3|m4a|wav|ogg|oga|flac|html?|md|markdown|csv|tsv)$/i;
const MAX_CANDIDATES = 24;

/** A path the reply names, made relative to `workspace`, or null if it isn't a workspace output. */
function toWorkspacePath(raw: string, workspace: string): string | null {
  let path = raw.trim().replace(/^<|>$/g, "").replace(/[.,;:!?]+$/, "");
  if (/^file:\/\//i.test(path)) {
    try {
      path = decodeURI(path.slice("file://".length));
    } catch {
      return null;
    }
  }
  if (!OUTPUT_FILE.test(path) || /^[a-z][a-z0-9+.-]*:/i.test(path) || path.startsWith("~")) return null;
  if (path.startsWith("/")) {
    const root = workspace.replace(/\/+$/, "") + "/";
    if (!path.startsWith(root)) return null;
    path = path.slice(root.length);
  }
  path = path.replace(/^(\.\/)+/, "");
  return path || null;
}

/** Paths to workspace files in a reply: in code spans, link targets, or bare in the text. */
export function outputPaths(text: string, workspace: string): string[] {
  const raw: string[] = [];
  for (const m of text.matchAll(/`([^`\n]+)`/g)) raw.push(m[1]);
  for (const m of text.matchAll(/\]\(\s*(<[^>\n]+>|[^)\s]+)/g)) raw.push(m[1]);
  for (const m of text.matchAll(/(?:^|[\s(\[="'])((?:file:\/\/)?[^\s()[\]"'`<>]+)/g)) raw.push(m[1]);
  const found = new Set<string>();
  for (const candidate of raw) {
    const path = toWorkspacePath(candidate, workspace);
    if (path) found.add(path);
    if (found.size === MAX_CANDIDATES) break;
  }
  return [...found];
}

/** Where the window loads an output. The familiar's id is the first folder, so a page's relative links resolve. */
export function outputUrl(base: string, agentId: string, path: string): string {
  const segments = path.split("/").map(encodeURIComponent).join("/");
  return `${base.replace(/\/+$/, "")}/${encodeURIComponent(agentId)}/${segments}`;
}

// Charts

export interface Series {
  name: string;
  values: (number | null)[];
}

export interface ChartData {
  /** What each row is, from the first column that isn't numbers. */
  labelName: string;
  labels: string[];
  series: Series[];
  /** Number columns past `MAX_SERIES`, left out of the chart. */
  omitted: number;
}

/** At most four series, so each keeps a color that stays distinct for colorblind readers. */
export const MAX_SERIES = 4;
const MAX_ROWS = 60;

/** A table cell as a number: `1,234`, `$12.50`, `45%`, `-3`. Null when blank, NaN when it's text. */
export function parseNumber(cell: string): number | null {
  const text = cell.trim().replace(/^[$€£¥]/, "").replace(/%$/, "").replace(/,(?=\d{3}(\D|$))/g, "");
  if (!text || text === "-" || text === "—") return null;
  return /^[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?$/i.test(text) ? Number(text) : Number.NaN;
}

/** A chart for a table with a label column and at least one other column of numbers, or null. */
export function tableChart(headers: string[], rows: string[][]): ChartData | null {
  if (rows.length < 2 || rows.length > MAX_ROWS) return null;
  const parsed = headers.map((_, col) => rows.map((row) => parseNumber(row[col] ?? "")));
  const numeric = headers.map((_, col) => parsed[col].every((v) => !Number.isNaN(v)) && parsed[col].some((v) => v !== null));
  // A table of only numbers, like years and totals, takes its labels from the first column.
  const labelCol = numeric.includes(false) ? numeric.indexOf(false) : 0;
  const all = headers
    .map((name, col) => ({ name: name.trim() || `Column ${col + 1}`, values: parsed[col], col }))
    .filter((s) => s.col !== labelCol && numeric[s.col]);
  if (!all.length) return null;
  const series = all.slice(0, MAX_SERIES).map(({ name, values }) => ({ name, values }));
  return { labelName: headers[labelCol].trim(), labels: rows.map((row) => (row[labelCol] ?? "").trim()), series, omitted: all.length - series.length };
}

/** Charts for the Markdown tables in a reply, in order. Tables without numbers have none. */
export function replyCharts(text: string): ChartData[] {
  if (!text.includes("|")) return [];
  const charts: ChartData[] = [];
  const visit = (tokens: { type: string; tokens?: unknown[] }[]) => {
    for (const token of tokens) {
      if (token.type === "table") {
        const table = token as Tokens.Table;
        const chart = tableChart(
          table.header.map((cell) => cell.text),
          table.rows.map((row) => row.map((cell) => cell.text)),
        );
        if (chart) charts.push(chart);
      } else if (token.type === "blockquote" || token.type === "list_item") {
        visit((token.tokens ?? []) as { type: string }[]);
      } else if (token.type === "list") {
        visit((token as Tokens.List).items);
      }
    }
  };
  visit(new Lexer({ gfm: true }).lex(text));
  return charts;
}

/** Comma- or tab-separated rows, with quoted cells. Stops after `limit` rows. */
export function parseDelimited(text: string, delimiter = ",", limit = 500): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let quoted = false;
  for (let i = 0; i < text.length && rows.length < limit; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') {
        cell += '"';
        i++;
      } else if (c === '"') quoted = false;
      else cell += c;
    } else if (c === '"' && cell === "") quoted = true;
    else if (c === delimiter) {
      row.push(cell);
      cell = "";
    } else if (c === "\n" || c === "\r") {
      if (c === "\r" && text[i + 1] === "\n") i++;
      row.push(cell);
      if (row.some((v) => v !== "")) rows.push(row);
      row = [];
      cell = "";
    } else cell += c;
  }
  if (rows.length < limit && (cell !== "" || row.length)) {
    row.push(cell);
    if (row.some((v) => v !== "")) rows.push(row);
  }
  return rows;
}

/** Round axis steps: 1, 2 or 5 times a power of ten. */
export function niceTicks(min: number, max: number, count = 4): number[] {
  const low = Math.min(0, min);
  const high = Math.max(0, max);
  if (low === high) return [0, 1];
  const raw = (high - low) / count;
  const power = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 5, 10].map((m) => m * power).find((s) => s >= raw) ?? raw;
  const ticks: number[] = [];
  for (let v = Math.floor(low / step) * step; v <= high + step * 1e-9; v += step) ticks.push(Number(v.toPrecision(12)));
  if (ticks[ticks.length - 1] < high) ticks.push(Number((ticks[ticks.length - 1] + step).toPrecision(12)));
  return ticks;
}

export function formatValue(value: number): string {
  const abs = Math.abs(value);
  if (abs >= 1e9) return `${+(value / 1e9).toFixed(1)}B`;
  if (abs >= 1e6) return `${+(value / 1e6).toFixed(1)}M`;
  if (abs >= 1e4) return `${+(value / 1e3).toFixed(1)}K`;
  return String(+value.toFixed(2));
}
