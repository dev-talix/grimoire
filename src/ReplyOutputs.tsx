import { createMemo, createSignal, For, Match, Show, Switch } from "solid-js";
import { Portal, type JSX } from "@solidjs/web";
import { api, createFetch, errorText, outputBase, type Agent } from "./api";
import { formatSize } from "./attachments";
import { BarsIcon, CloseIcon, FileIcon, FolderIcon, GlobeIcon } from "./icons";
import { openLinks, renderMarkdown } from "./markdown";
import { formatValue, MAX_SERIES, niceTicks, outputPaths, outputUrl, parseDelimited, replyCharts, tableChart, type ChartData, type Output } from "./outputs";
import { Sheet } from "./ui";
import "./outputs.css";

const PlayIcon = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" aria-hidden="true">
    <path d="M5 3.2v9.6L12.6 8z" />
  </svg>
);

const WaveIcon = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">
    <path d="M2.5 7v2M5.2 4.5v7M8 2.5v11M10.8 5v6M13.5 7v2" />
  </svg>
);

const KIND_ICONS: Record<Exclude<Output["kind"], "image">, () => JSX.Element> = {
  video: PlayIcon,
  audio: WaveIcon,
  page: GlobeIcon,
  markdown: FileIcon,
  table: BarsIcon,
};

const urlFor = (agentId: string, path: string) => outputUrl(outputBase(), agentId, path);

/** Files the reply names that exist in the familiar's workspace, as thumbnails and chips that open a viewer. */
export function ReplyOutputs(props: { agent: Agent; text: string }) {
  const paths = createMemo(() => outputPaths(props.text, props.agent.workspace));
  const outputs = createFetch(
    () => ({ agentId: props.agent.id, paths: paths() }),
    ({ agentId, paths }) => (paths.length ? api.listOutputs(agentId, paths) : Promise.resolve([])),
  );
  const [viewing, setViewing] = createSignal<Output | null>(null);
  return (
    <Show when={outputs()?.length}>
      <div class="reply-outputs" role="group" aria-label="Files from this reply">
        <For each={outputs() ?? []}>
          {(output) => (
            <Show
              when={output.kind === "image"}
              fallback={
                <button class="attach-chip sent output-chip" title={`View ${output.path}`} onClick={() => setViewing(output)}>
                  {KIND_ICONS[output.kind as keyof typeof KIND_ICONS]()}
                  <span class="attach-name">{output.name}</span>
                  <span class="attach-size">{formatSize(output.size)}</span>
                </button>
              }
            >
              <button class="attach-thumb sent output-thumb" title={`View ${output.path}`} onClick={() => setViewing(output)}>
                <img src={urlFor(props.agent.id, output.path)} alt={output.name} loading="lazy" />
              </button>
            </Show>
          )}
        </For>
      </div>
      <Show when={viewing()}>
        {(output) => <Portal mount={document.body}><OutputViewer agentId={props.agent.id} output={output()} onClose={() => setViewing(null)} /></Portal>}
      </Show>
    </Show>
  );
}

/** A chart button for each table of numbers in the reply. The table above stays the readable version. */
export function ReplyCharts(props: { text: string }) {
  const charts = createMemo(() => replyCharts(props.text));
  const [open, setOpen] = createSignal<number | null>(null);
  return (
    <Show when={charts().length}>
      <div class="reply-charts">
        <For each={charts()}>
          {(chart, index) => (
            <>
              <button
                class="ghost small chart-toggle"
                aria-expanded={open() === index() ? "true" : "false"}
                onClick={() => setOpen(open() === index() ? null : index())}
              >
                <BarsIcon />
                <span>{open() === index() ? "Hide chart" : charts().length > 1 ? `Chart table ${index() + 1}` : "Chart this table"}</span>
              </button>
              <Show when={open() === index()}>
                <Chart chart={chart} />
              </Show>
            </>
          )}
        </For>
      </div>
    </Show>
  );
}

const TABLE_PREVIEW_ROWS = 200;

function DataTable(props: { headers: string[]; rows: string[][] }) {
  return (
    <div class="output-table">
      <table>
        <thead>
          <tr>
            <For each={props.headers}>{(cell) => <th>{cell}</th>}</For>
          </tr>
        </thead>
        <tbody>
          <For each={props.rows.slice(0, TABLE_PREVIEW_ROWS)}>
            {(row) => (
              <tr>
                <For each={props.headers}>{(_, col) => <td>{row[col()] ?? ""}</td>}</For>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  );
}

function TextOutput(props: { agentId: string; output: Output }) {
  const read = createFetch(
    () => props.output.path,
    (path) => api.readOutputText(props.agentId, path).then((text) => ({ text, error: "" }), (e) => ({ text: "", error: errorText(e) })),
  );
  const text = () => read()?.text ?? "";
  const table = createMemo(() => {
    const value = read()?.text;
    if (value === undefined || props.output.kind !== "table") return null;
    const rows = parseDelimited(value, props.output.name.toLowerCase().endsWith(".tsv") ? "\t" : ",");
    const [headers = [], ...body] = rows;
    return { headers, body, chart: tableChart(headers, body) };
  });
  return (
    <Switch>
      <Match when={!read()}>
        <p class="hint">Loading {props.output.name}</p>
      </Match>
      <Match when={read()?.error}>
        {(error) => <p class="error-box">{error()}</p>}
      </Match>
      <Match when={table()}>
        {(t) => (
          <>
            <Show when={t().chart}>{(chart) => <Chart chart={chart()} />}</Show>
            <DataTable headers={t().headers} rows={t().body} />
            <Show when={t().body.length > TABLE_PREVIEW_ROWS}>
              <p class="hint">Showing the first {TABLE_PREVIEW_ROWS} rows.</p>
            </Show>
          </>
        )}
      </Match>
      <Match when={props.output.kind === "markdown"}>
        <div class="md output-markdown" innerHTML={renderMarkdown(text())} onClick={openLinks} />
      </Match>
    </Switch>
  );
}

/** Shows one output. Pages load with scripts, forms and network off; Grimoire draws Markdown and CSV itself. */
export function OutputViewer(props: { agentId: string; output: Output; onClose: () => void }) {
  const [error, setError] = createSignal("");
  const url = () => urlFor(props.agentId, props.output.path);
  const failed = () => setError(`Grimoire couldn't load ${props.output.name}. It may have moved or been deleted.`);
  const reveal = () => api.revealOutput(props.agentId, props.output.path).catch((e) => setError(errorText(e)));
  return (
    <Sheet label={props.output.name} onClose={props.onClose} wide>
      <div class="output-viewer" data-kind={props.output.kind}>
        <header class="output-header">
          <div class="output-title">
            <h1>{props.output.name}</h1>
            <span class="hint">
              {props.output.path} · {formatSize(props.output.size)}
            </span>
          </div>
          <button class="ghost small" onClick={reveal}>
            <FolderIcon />
            <span>Show in Finder</span>
          </button>
          <button class="icon-button" aria-label="Close" title="Close (Esc)" onClick={props.onClose}>
            <CloseIcon />
          </button>
        </header>
        <Show when={error()}>
          <p class="error-box" role="alert">
            {error()}
          </p>
        </Show>
        <div class="output-body">
          <Switch>
            <Match when={props.output.kind === "image"}>
              <img class="output-media" src={url()} alt={props.output.name} onError={failed} />
            </Match>
            <Match when={props.output.kind === "video"}>
              <video class="output-media" src={url()} controls playsinline preload="metadata" onError={failed} />
            </Match>
            <Match when={props.output.kind === "audio"}>
              <audio class="output-audio" src={url()} controls preload="metadata" onError={failed} />
            </Match>
            <Match when={props.output.kind === "page"}>
              <iframe class="output-page" src={url()} title={props.output.name} sandbox="" referrerpolicy="no-referrer" />
              <p class="hint">Reports show local content. Scripts and external resources are blocked.</p>
            </Match>
            <Match when={props.output.kind === "markdown" || props.output.kind === "table"}>
              <TextOutput agentId={props.agentId} output={props.output} />
            </Match>
          </Switch>
        </div>
      </div>
    </Sheet>
  );
}

// Chart geometry, in viewBox units.
const W = 560;
const H = 220;
const PAD = { top: 12, right: 12, bottom: 28, left: 48 };
const PLOT_W = W - PAD.left - PAD.right;
const PLOT_H = H - PAD.top - PAD.bottom;
const MIN_LABEL_GAP = 64;

/** A bar with 4px rounded ends away from the baseline. */
function barPath(x: number, base: number, top: number, width: number): string {
  const r = Math.min(4, width / 2, Math.abs(base - top));
  const dir = top < base ? 1 : -1;
  return [
    `M${x},${base}`,
    `V${top + dir * r}`,
    `Q${x},${top} ${x + r},${top}`,
    `H${x + width - r}`,
    `Q${x + width},${top} ${x + width},${top + dir * r}`,
    `V${base}`,
    "Z",
  ].join(" ");
}

/** A bar or line chart Grimoire draws from a table, with a tooltip, a legend that hides series, and keyboard stepping. */
export function Chart(props: { chart: ChartData }) {
  const [form, setForm] = createSignal<"bar" | "line">("bar");
  const [hidden, setHidden] = createSignal<ReadonlySet<number>>(new Set());
  const [hover, setHover] = createSignal<number | null>(null);
  const count = () => props.chart.labels.length;
  const visible = createMemo(() => props.chart.series.map((s, i) => ({ ...s, slot: i })).filter((s) => !hidden().has(s.slot)));
  const ticks = createMemo(() => {
    const values = visible().flatMap((s) => s.values.filter((v): v is number => v !== null));
    return niceTicks(Math.min(0, ...values), Math.max(0, ...values));
  });
  const y = (v: number) => {
    const t = ticks();
    const low = t[0];
    const high = t[t.length - 1];
    return PAD.top + PLOT_H - ((v - low) / (high - low)) * PLOT_H;
  };
  const band = () => PLOT_W / count();
  const cx = (i: number) => PAD.left + band() * (i + 0.5);
  const labelEvery = () => Math.max(1, Math.ceil(MIN_LABEL_GAP / band()));
  const toggle = (slot: number) => {
    const next = new Set(hidden());
    if (next.has(slot)) next.delete(slot);
    else if (visible().length > 1) next.add(slot);
    setHidden(next);
  };
  const linePath = (values: (number | null)[]) =>
    values
      .map((v, i) => (v === null ? null : `${i === 0 || values[i - 1] === null ? "M" : "L"}${cx(i)},${y(v)}`))
      .filter(Boolean)
      .join(" ");
  const bars = createMemo(() => {
    const series = visible();
    const groupW = Math.max(2, band() * 0.72);
    const barW = Math.max(1, (groupW - 2 * (series.length - 1)) / series.length);
    const base = y(0);
    return series.flatMap((s, k) =>
      s.values.map((v, i) => (v === null ? null : { slot: s.slot, d: barPath(cx(i) - groupW / 2 + k * (barW + 2), base, y(v), barW), i })),
    );
  });
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const step = e.key === "ArrowRight" ? 1 : -1;
    setHover(Math.min(count() - 1, Math.max(0, (hover() ?? (step > 0 ? -1 : count())) + step)));
  };
  const summary = () =>
    `${form() === "bar" ? "Bar" : "Line"} chart of ${props.chart.series.map((s) => s.name).join(", ")} by ${props.chart.labelName || "row"}, ${count()} rows`;
  const tip = () => hover() ?? 0;
  const truncate = (label: string) => (label.length > 12 ? `${label.slice(0, 11)}…` : label);
  return (
    <figure class="output-chart">
      <div class="chart-controls">
        <Show when={props.chart.series.length > 1}>
          <div class="chart-legend">
            <For each={props.chart.series}>
              {(s, i) => (
                <button class="chart-key" aria-pressed={hidden().has(i()) ? "false" : "true"} title={hidden().has(i()) ? `Show ${s.name}` : `Hide ${s.name}`} onClick={() => toggle(i())}>
                  <i class={`chart-swatch series-${i() + 1}`} />
                  <span>{s.name}</span>
                </button>
              )}
            </For>
          </div>
        </Show>
        <span class="spacer" />
        <div class="chart-forms" role="group" aria-label="Chart type">
          <button class={["chart-form", { on: form() === "bar" }]} aria-pressed={form() === "bar" ? "true" : "false"} onClick={() => setForm("bar")}>
            Bars
          </button>
          <button class={["chart-form", { on: form() === "line" }]} aria-pressed={form() === "line" ? "true" : "false"} onClick={() => setForm("line")}>
            Line
          </button>
        </div>
      </div>
      <div class="chart-frame" tabindex="0" aria-label={`${summary()}. Use the arrow keys to read values.`} onKeyDown={onKey} onMouseLeave={() => setHover(null)} onBlur={() => setHover(null)}>
        <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={summary()}>
          <For each={ticks()}>
            {(tick) => (
              <>
                <line class={["chart-grid", { zero: tick === 0 }]} x1={PAD.left} x2={W - PAD.right} y1={y(tick)} y2={y(tick)} />
                <text class="chart-axis" x={PAD.left - 8} y={y(tick)} text-anchor="end" dominant-baseline="middle">
                  {formatValue(tick)}
                </text>
              </>
            )}
          </For>
          <For each={props.chart.labels}>
            {(label, i) => (
              <Show when={i() % labelEvery() === 0}>
                <text class="chart-axis" x={cx(i())} y={H - 8} text-anchor="middle">
                  {truncate(label)}
                </text>
              </Show>
            )}
          </For>
          <Show when={hover() !== null}>
            <rect class="chart-hover-band" x={PAD.left + band() * tip()} y={PAD.top} width={band()} height={PLOT_H} />
          </Show>
          <Show
            when={form() === "line"}
            fallback={<For each={bars()}>{(bar) => bar && <path class={`chart-bar series-${bar.slot + 1}`} d={bar.d} />}</For>}
          >
            <For each={visible()}>
              {(s) => (
                <>
                  <path class={`chart-line series-${s.slot + 1}`} d={linePath(s.values)} />
                  <For each={s.values}>
                    {(v, i) =>
                      v !== null && (count() <= 24 || hover() === i()) && <circle class={`chart-dot series-${s.slot + 1}`} cx={cx(i())} cy={y(v)} r="4" />
                    }
                  </For>
                </>
              )}
            </For>
          </Show>
          <For each={props.chart.labels}>
            {(_, i) => <rect class="chart-hit" x={PAD.left + band() * i()} y={PAD.top} width={band()} height={PLOT_H} onMouseEnter={() => setHover(i())} />}
          </For>
        </svg>
        <Show when={hover() !== null}>
          <div class="chart-tip" style={{ left: `${Math.min(85, Math.max(15, (cx(tip()) / W) * 100))}%` }} role="status">
            <strong>{props.chart.labels[tip()] || `Row ${tip() + 1}`}</strong>
            <For each={visible()}>
              {(s) => (
                <span>
                  <i class={`chart-swatch series-${s.slot + 1}`} />
                  {s.name}: {s.values[tip()] === null ? "no value" : s.values[tip()]!.toLocaleString()}
                </span>
              )}
            </For>
          </div>
        </Show>
      </div>
      <Show when={props.chart.omitted}>
        <figcaption class="hint">
          Charts show up to {MAX_SERIES} number columns, so {props.chart.omitted} more {props.chart.omitted === 1 ? "isn't" : "aren't"} drawn.
        </figcaption>
      </Show>
    </figure>
  );
}
