import type { Provider } from "./api";

type BrandedProvider = Exclude<Provider, "acp">;

// Lobe Icons, @lobehub/icons-static-svg 1.107.0. Monochrome marks follow the active theme.
const providerLogos: Record<BrandedProvider, string> = {
  codex: "codex-color",
  claude: "claude-color",
  antigravity: "antigravity-color",
  grok: "grok",
  "opencode-agent": "opencode",
  muse: "muse-color",
  copilot: "githubcopilot",
  opencode: "opencode",
  google: "gemini-color",
  xai: "grok",
  deepseek: "deepseek-color",
  openrouter: "openrouter",
  mistral: "mistral-color",
  groq: "groq",
  moonshotai: "kimi",
  zai: "zai",
  minimax: "minimax-color",
  ollama: "ollama",
  lmstudio: "lmstudio",
};

export default function ProviderLogo(props: { provider: BrandedProvider }) {
  const name = providerLogos[props.provider];
  const src = new URL(`./assets/providers/${name}.svg?no-inline`, import.meta.url).href;
  return name.endsWith("-color")
    ? <img class="provider-logo" src={src} alt="" />
    : <span class="provider-logo" aria-hidden="true" style={{ "mask-image": `url("${src}")`, "-webkit-mask-image": `url("${src}")` }} />;
}
