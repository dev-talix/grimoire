import { createMemo, createSignal, For, onCleanup } from "solid-js";
import BotAvatar, { type Mood } from "./BotAvatar";
import { EYES, PALETTE, SHAPE_STYLES, isHexColor, randomAvatar, type Avatar, type PartOption, type Shape } from "./avatar";
import { ShuffleIcon } from "./icons";
import { rovingRadioKey } from "./roving";
import { Segmented } from "./ui";

type PartKey = "shape" | "eyes";

function radioMove(e: KeyboardEvent, index: number, total: number, onSelect: (next: number) => void, group: HTMLElement) {
  rovingRadioKey(e, index, total, onSelect, group, '[role="radio"], input[type="color"]');
}

function PartRow<K extends PartKey>(props: {
  title: string;
  part: K;
  options: PartOption<Avatar[K]>[];
  avatar: Avatar;
  onChange: (avatar: Avatar) => void;
}) {
  let groupEl!: HTMLDivElement;
  return (
    <div ref={groupEl} class="studio-row" role="radiogroup" aria-label={props.title}>
      <span class="studio-label">{props.title}</span>
      <div class={["studio-options", { "shape-grid": props.part === "shape" }]}>
        <For each={props.options}>
          {(option, index) => {
            const variant = (): Avatar => ({ ...props.avatar, [props.part]: option.value });
            const selected = () => props.avatar[props.part] === option.value;
            return (
              <button
                type="button"
                role="radio"
                class={["studio-option", { selected: selected() }]}
                aria-checked={selected() ? "true" : "false"}
                tabindex={selected() ? 0 : -1}
                aria-label={`${props.title}: ${option.label}`}
                title={option.label}
                onClick={() => props.onChange(variant())}
                onKeyDown={(e) =>
                  radioMove(
                    e,
                    index(),
                    props.options.length,
                    (next) => props.onChange({ ...props.avatar, [props.part]: props.options[next].value }),
                    groupEl,
                  )
                }
              >
                <BotAvatar avatar={variant()} size={28} alive={false} />
              </button>
            );
          }}
        </For>
      </div>
    </div>
  );
}

const PREVIEW_MOODS: Mood[] = ["idle", "happy", "idle", "working", "idle", "concerned"];

export default function AvatarStudio(props: { avatar: Avatar; name: string; onChange: (avatar: Avatar) => void }) {
  const [step, setStep] = createSignal(0);
  const cycle = setInterval(() => setStep((n) => (n + 1) % PREVIEW_MOODS.length), 2400);
  onCleanup(() => clearInterval(cycle));
  const previewMood = () => PREVIEW_MOODS[step()];
  const custom = () => !PALETTE.some((p) => p.value === props.avatar.color);
  const setColor = (color: string) => isHexColor(color) && props.onChange({ ...props.avatar, color: color.toLowerCase() });
  let colorGroup!: HTMLDivElement;
  const style = createMemo(() => SHAPE_STYLES.find((s) => s.shapes.some((shape) => shape.value === props.avatar.shape)) ?? SHAPE_STYLES[0]);
  // The shape last worn in each style, so looking at another style and coming back changes nothing.
  const worn: Record<string, Shape> = {};
  const change = (next: Avatar) => {
    worn[style().value] = props.avatar.shape;
    props.onChange(next);
  };
  const setStyle = (next: string) => {
    if (next === style().value) return;
    change({ ...props.avatar, shape: worn[next] ?? SHAPE_STYLES.find((s) => s.value === next)!.shapes[0].value });
  };

  return (
    <div class="studio">
      <div class="studio-stage">
        <BotAvatar avatar={props.avatar} size={112} fluid mood={previewMood()} label={`${props.name || "New familiar"} avatar`} />
        <button type="button" class="ghost small" onClick={() => change(randomAvatar())}>
          <ShuffleIcon /> Shuffle
        </button>
      </div>
      <div class="studio-controls">
        <div class="studio-row">
          <span class="studio-label">Style</span>
          <Segmented label="Style" value={style().value} options={SHAPE_STYLES} onChange={setStyle} />
        </div>
        <PartRow title="Shape" part="shape" options={style().shapes} avatar={props.avatar} onChange={props.onChange} />
        <PartRow title="Eyes" part="eyes" options={EYES} avatar={props.avatar} onChange={props.onChange} />
        <div ref={colorGroup} class="studio-row" role="radiogroup" aria-label="Color">
          <span class="studio-label">Color</span>
          <div class="studio-options swatches">
            <For each={PALETTE}>
              {(swatch, index) => {
                const selected = () => props.avatar.color === swatch.value;
                return (
                  <button
                    type="button"
                    role="radio"
                    class={["swatch", { selected: selected() }]}
                    aria-checked={selected() ? "true" : "false"}
                    tabindex={selected() ? 0 : -1}
                    aria-label={`Color: ${swatch.label}`}
                    title={swatch.label}
                    style={{ "--swatch": swatch.value }}
                    onClick={() => setColor(swatch.value)}
                    onKeyDown={(e) =>
                      radioMove(
                        e,
                        index(),
                        PALETTE.length + 1,
                        (next) => {
                          if (next < PALETTE.length) setColor(PALETTE[next].value);
                        },
                        colorGroup,
                      )
                    }
                  />
                );
              }}
            </For>
            <label
              class={["swatch custom", { selected: custom() }]}
              title="Pick any color"
              style={{ "--swatch": custom() ? props.avatar.color : "transparent" }}
            >
              <input
                type="color"
                aria-label="Custom color"
                tabindex={custom() ? 0 : -1}
                value={props.avatar.color}
                onInput={(e) => setColor(e.currentTarget.value)}
                onKeyDown={(e) =>
                  radioMove(
                    e,
                    PALETTE.length,
                    PALETTE.length + 1,
                    (next) => {
                      if (next < PALETTE.length) setColor(PALETTE[next].value);
                    },
                    colorGroup,
                  )
                }
              />
            </label>
          </div>
        </div>
      </div>
    </div>
  );
}
