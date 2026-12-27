import { Channel } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { api, errorText, isCloud, PROVIDER_NAMES, type SignInProvider, type SignInStep } from "./api";
import { CLOUD_PROVIDERS } from "./models";
import ProviderLogo from "./ProviderLogo";
import { Segmented, Sheet } from "./ui";

export default function ProviderSignIn(props: { provider: SignInProvider; onClose: () => void; onSuccess: () => void }) {
  const choose = props.provider === "opencode-agent";
  const [provider, setProvider] = createSignal<SignInProvider>(choose ? "opencode" : props.provider);
  const [method, setMethod] = createSignal<"subscription" | "key">("subscription");
  const needsKey = () => isCloud(provider()) && (provider() !== "xai" || method() === "key");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [link, setLink] = createSignal("");
  const [code, setCode] = createSignal("");
  const [copied, setCopied] = createSignal("");
  const title = () => `Sign in to ${PROVIDER_NAMES[props.provider]}`;
  let active: Channel<SignInStep> | undefined;
  let input: HTMLInputElement | undefined;

  onCleanup(() => {
    if (active) void emit(`sign_in_${active.id}`, false).catch(() => {});
    active = undefined;
  });

  const start = async () => {
    if (active) return;
    setError("");
    setLink("");
    setCode("");
    setCopied("");
    const key = needsKey() ? input?.value.trim() : undefined;
    if (needsKey() && !key) return setError("Enter your API key.");
    if (input) input.value = "";
    setBusy(true);
    const channel = new Channel<SignInStep>((step) => {
      if (step === "ready") {
        void emit(`sign_in_${channel.id}`, active === channel).catch(() => {});
        return;
      }
      if (active !== channel) return;
      if ("link" in step) setLink(step.link);
      else setCode(step.code);
    });
    active = channel;
    try {
      const success = await api.openSignIn(provider(), channel, key);
      if (active !== channel) return;
      active = undefined;
      if (success) props.onSuccess();
      props.onClose();
    } catch (e) {
      if (active !== channel) return;
      active = undefined;
      setBusy(false);
      setError(errorText(e));
    }
  };
  onSettled(() => {
    if (!choose && !needsKey() && provider() !== "xai" && provider() !== "copilot") void start();
  });

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(text);
    } catch {
      setError("Couldn't copy to the clipboard. Try again.");
    }
  };

  return (
    <Sheet label={title()} onClose={props.onClose}>
      <form class="provider-sign-in" onSubmit={(e) => { e.preventDefault(); void start(); }}>
        <h1><ProviderLogo provider={props.provider} />{title()}</h1>
        <Show when={!busy()}>
          <Show when={choose}>
            <label class="field">
              <span>Provider</span>
              <select value={provider()} onChange={(e) => {
                setProvider(e.currentTarget.value as SignInProvider);
                if (input) input.value = "";
                setError("");
              }}>
                <For each={[...CLOUD_PROVIDERS, "copilot"] as const}>{(id) => <option value={id}>{PROVIDER_NAMES[id]}</option>}</For>
              </select>
            </label>
          </Show>
          <Show when={provider() === "xai"}>
            <Segmented label="Sign-in method" value={method()} options={[
              { value: "subscription", label: "SuperGrok" }, { value: "key", label: "API key" },
            ]} onChange={setMethod} />
          </Show>
          <Show when={needsKey()}>
            <label class="field">
              <span>{PROVIDER_NAMES[provider()]} API key</span>
              <input type="password" ref={input} autocomplete="off" spellcheck={false} required maxlength={4096} />
            </label>
            <p class="hint">OpenCode saves this key on your Mac. The provider may charge for usage.</p>
          </Show>
          <Show when={provider() === "copilot"}>
            <p class="hint">Continue with GitHub.com through OpenCode. GitHub may charge for usage beyond your Copilot plan.</p>
          </Show>
          <Show when={choose || provider() === "copilot"}>
            <details class="hint"><summary>Other sign-in methods</summary>Run <code>opencode auth login</code> in your terminal, then refresh.</details>
          </Show>
        </Show>
        <Show when={busy()}>
          <p class="hint" role="status">
            {needsKey() ? "Saving your key in OpenCode…" : "Continue in your browser. Grimoire will refresh your account when you finish."}
          </p>
          <Show when={code()}>{(value) => (
            <div class="model-heading">
              <span>Device code <code>{value()}</code></span>
              <button type="button" class="ghost small" onClick={() => void copy(value())}>{copied() === value() ? "Copied" : "Copy code"}</button>
            </div>
          )}</Show>
        </Show>
        <Show when={error()}><p class="error-box" role="alert">{error()}</p></Show>
        <div class="form-actions">
          <Show when={busy() && link()}>
            <button type="button" class="ghost small" onClick={() => void copy(link())}>{copied() === link() ? "Copied" : "Copy sign-in link"}</button>
          </Show>
          <span class="spacer" />
          <button type="button" class="ghost" onClick={props.onClose}>Cancel</button>
          <Show when={!busy()}><button type="submit" class="primary">{needsKey() ? "Connect" : error() ? "Try again" : "Continue in browser"}</button></Show>
        </div>
      </form>
    </Sheet>
  );
}
