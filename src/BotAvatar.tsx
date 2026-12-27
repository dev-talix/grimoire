import { createMemo, createSignal, Match, onCleanup, onSettled, Show, Switch } from "solid-js";
import { onCue } from "./animator";
import { inkFor, luminance, shade, type Avatar, type Eyes } from "./avatar";
import { INK } from "./familiars/solid";
import { GLYPHS } from "./glyphs";

export type Mood = "idle" | "working" | "happy" | "concerned";

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const BLINK_MS = 190;
const GLANCE_MS = 1300;
const FIDGET_MS = 700;
const WINK_MS = 420;

/** Half-widths and pupil size of a googly eye, for each eye style. */
const GOOGLY: Record<Eyes, { rx: number; ry: number; pupil: number }> = {
  pill: { rx: 4.7, ry: 6.3, pupil: 2.9 },
  dot: { rx: 5.4, ry: 5.4, pupil: 2.9 },
  slit: { rx: 5.8, ry: 3.6, pupil: 2.5 },
};

/** `side` tilts a worried eye outward. A lone eye has side 0 and stays level. */
function Eye(props: { x: number; y: number; k: number; kind: Eyes; mood: Mood; color: string; side: -1 | 0 | 1; googly?: boolean }) {
  const k = () => props.k;
  // An eye style from a newer version draws as pills, like it does on the other shapes.
  const googly = () => GOOGLY[props.kind] ?? GOOGLY.pill;
  return (
    <Switch>
      <Match when={props.mood === "happy"}>
        <path
          class="eye-mood"
          d={`M${props.x - 3.6 * k()} ${props.y + 1.6 * k()}q${3.6 * k()} ${-5.6 * k()} ${7.2 * k()} 0`}
          stroke={props.color}
          stroke-width={3.2 * k()}
          stroke-linecap="round"
          fill="none"
        />
      </Match>
      <Match when={props.googly && props.mood === "concerned"}>
        <g transform={`rotate(${props.side * 16} ${props.x} ${props.y})`}>
          <g class="eye-mood">
            <path
              d={`M${props.x - 5.2 * k()} ${props.y - k()}h${10.4 * k()}a${5.2 * k()} ${5.6 * k()} 0 0 1 ${-10.4 * k()} 0z`}
              fill={props.color}
            />
            <circle cx={props.x} cy={props.y + 1.7 * k()} r={2.5 * k()} fill={INK} />
          </g>
        </g>
      </Match>
      <Match when={props.googly}>
        <ellipse cx={props.x} cy={props.y} rx={googly().rx * k()} ry={googly().ry * k()} fill={props.color} />
        <g class="eye-pupil">
          <circle cx={props.x} cy={props.y + 0.6 * k()} r={googly().pupil * k()} fill={INK} />
          <circle cx={props.x + k()} cy={props.y - 0.6 * k()} r={0.95 * k()} fill="#ffffff" />
        </g>
      </Match>
      <Match when={props.mood === "concerned"}>
        {/* Rotate on a plain group: CSS transform-origin on .eye-mood would skew an attribute rotate. */}
        <g transform={`rotate(${props.side * 18} ${props.x} ${props.y + 0.8 * k()})`}>
          <rect
            class="eye-mood"
            x={props.x - 3.6 * k()}
            y={props.y - 0.8 * k()}
            width={7.2 * k()}
            height={3.2 * k()}
            rx={1.6 * k()}
            fill={props.color}
          />
        </g>
      </Match>
      <Match when={props.kind === "dot"}>
        <circle cx={props.x} cy={props.y} r={3 * k()} fill={props.color} />
      </Match>
      <Match when={props.kind === "slit"}>
        <rect x={props.x - 3.5 * k()} y={props.y - 1.75 * k()} width={7 * k()} height={3.5 * k()} rx={1.75 * k()} fill={props.color} />
      </Match>
      <Match when={true}>
        <rect x={props.x - 2.25 * k()} y={props.y - 4 * k()} width={4.5 * k()} height={8 * k()} rx={2.25 * k()} fill={props.color} />
      </Match>
    </Switch>
  );
}

export default function BotAvatar(props: {
  avatar: Avatar;
  size?: number;
  working?: boolean;
  mood?: Mood;
  fluid?: boolean;
  alive?: boolean;
  /** Fills an outline shape with its color, which reads better at menu size. */
  solid?: boolean;
  label?: string;
}) {
  const size = () => props.size ?? 32;
  const stroke = () => (size() >= 72 ? 3 : size() >= 40 ? 2.4 : 1.8);
  const deep = createMemo(() => !props.solid && luminance(props.avatar.color) < 0.08);
  const color = createMemo(() => {
    const light = luminance(props.avatar.color);
    // A solid one sits on a light or a dark menu, so a near-black has to stand out on both.
    if (props.solid && light < 0.12) return shade(props.avatar.color, 0.3);
    return light > 0.4 ? shade(props.avatar.color, -0.2) : props.avatar.color;
  });
  // A linked Mac or paired phone can be on another version, with shapes this one has never heard of.
  const glyph = createMemo(() => GLYPHS[props.avatar.shape] ?? GLYPHS.orbit);
  const body = createMemo(() => glyph().body({ color: color(), stroke: stroke(), detail: size() >= 40, solid: props.solid }));
  const eyeColor = createMemo(() => glyph().eyeColor?.(color()) ?? (props.solid ? inkFor(color()) : color()));
  // An outline's eyes are small for a filled body. The shapes that are always filled have eyes to match.
  const eyeScale = () => glyph().eyes.scale * (props.solid && !glyph().eyeColor ? 1.25 : 1);
  const oneEye = () => glyph().eyes.left === glyph().eyes.right;
  const mood = (): Mood => props.mood ?? (props.working ? "working" : "idle");
  const floating = () => mood() === "working" && !reducedMotion();

  const [blinking, setBlinking] = createSignal(false);
  const [glance, setGlance] = createSignal(0);
  const [fidget, setFidget] = createSignal(false);
  const [winking, setWinking] = createSignal(false);
  let timers: number[] = [];
  const later = (fn: () => void, ms: number) => timers.push(window.setTimeout(fn, ms));

  onSettled(() => {
    if (props.alive === false) return;
    return onCue((cue) => {
      if (mood() === "happy" || mood() === "concerned") return;
      if (cue === "blink") {
        setBlinking(true);
        later(() => setBlinking(false), BLINK_MS);
      } else if (mood() !== "idle") {
        return;
      } else if (cue === "wink") {
        setWinking(true);
        later(() => setWinking(false), WINK_MS);
      } else if (cue === "fidget") {
        setFidget(true);
        later(() => setFidget(false), FIDGET_MS);
      } else if (glance() === 0) {
        setGlance(cue === "glance-left" ? -1 : 1);
        later(() => setGlance(0), GLANCE_MS);
      }
    });
  });
  onCleanup(() => timers.forEach(clearTimeout));

  return (
    <svg
      class={[`bot-avatar shape-${props.avatar.shape} mood-${mood()}`, { deep: deep(), solid: !!glyph().eyeColor, fidget: fidget(), "glance-l": glance() < 0, "glance-r": glance() > 0 }]}
      width={size()}
      height={size()}
      viewBox="-4 -4 72 72"
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : "true"}
    >
      <g>
        <Show when={floating()}>
          <animateTransform
            attributeName="transform"
            type="translate"
            dur="2.6s"
            repeatCount="indefinite"
            values="0 0;0 -2.2;0 0"
            keyTimes="0;0.5;1"
            calcMode="spline"
            keySplines="0.45 0 0.55 1;0.45 0 0.55 1"
          />
        </Show>
        <Show when={glyph()} keyed>
          {(_shape) => (
            <g class={["bot-glyph", { pop: !!props.fluid }]}>
              <g class="bot-body">
                <g innerHTML={body()} />
                <g
                  class={["bot-eyes", { scanning: mood() === "working" }]}
                  style={{ transform: `translateX(${glance() * 2.4}px)` }}
                >
                  <Show when={!oneEye()}>
                    <g class={["bot-eye", { blink: blinking() }]}>
                      <Eye
                        x={glyph().eyes.left}
                        y={glyph().eyes.y}
                        k={eyeScale()}
                        kind={props.avatar.eyes}
                        mood={mood()}
                        color={eyeColor()}
                        side={-1}
                        googly={glyph().googly}
                      />
                    </g>
                  </Show>
                  <g class={["bot-eye wink-eye", { blink: blinking(), wink: winking() }]}>
                    <Eye
                      x={glyph().eyes.right}
                      y={glyph().eyes.y}
                      k={eyeScale()}
                      kind={props.avatar.eyes}
                      mood={mood()}
                      color={eyeColor()}
                      side={oneEye() ? 0 : 1}
                      googly={glyph().googly}
                    />
                  </g>
                </g>
              </g>
            </g>
          )}
        </Show>
      </g>
    </svg>
  );
}
