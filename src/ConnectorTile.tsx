import { Show } from "solid-js";
import { PALETTE } from "./avatar";
import "./connectors.css";

// `<id>.svg` marks follow the theme's text color. `<id>-color` files keep their own.
const files = import.meta.glob<string>("./assets/connectors/*.{svg,png}", { eager: true, query: "?no-inline", import: "default" });
const logos = Object.fromEntries(Object.entries(files).map(([path, url]) => [path.replace(/^.*\/|\.\w+$/g, ""), url]));

/** A service's logo, or its first letter when Grimoire doesn't have one. `logo` is a catalog or preset id. */
export default function ConnectorTile(props: { name: string; logo?: string | null; on?: boolean }) {
  const color = () => logos[`${props.logo}-color`];
  const mark = () => logos[`${props.logo}`];
  const branded = () => !!(color() || mark());
  return (
    <span
      class={["connector-tile", { on: props.on, branded: branded() }]}
      style={{ "--tint": PALETTE[props.name.charCodeAt(0) % PALETTE.length].value }}
      aria-hidden="true"
    >
      <Show when={branded()} fallback={props.name.charAt(0).toUpperCase()}>
        <Show when={color()} fallback={<span class="connector-logo" style={{ "mask-image": `url("${mark()}")`, "-webkit-mask-image": `url("${mark()}")` }} />}>
          {(src) => <img class="connector-logo" src={src()} alt="" />}
        </Show>
      </Show>
    </span>
  );
}
