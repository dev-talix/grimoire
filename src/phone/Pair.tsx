import { createSignal, Show } from "solid-js";
import { api, errorText } from "./api";
import { device, native } from "./native";
import { macAddress, parsePairing } from "./pairing";

export default function Pair(props: { onPaired: () => void }) {
  const [code, setCode] = createSignal("");
  const [name, setName] = createSignal(native ? "My phone" : "");
  const [origin, setOrigin] = createSignal("");
  const [error, setError] = createSignal("");
  const [pairing, setPairing] = createSignal(false);
  const ready = () => code().length === 8 && name().trim().length > 0 && !pairing() && (!native || origin().trim().length > 0);

  const scan = async () => {
    setPairing(true);
    setError("");
    try {
      const result = parsePairing(await device<string>("scan"));
      setOrigin(result.origin);
      setCode(result.code);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setPairing(false);
    }
  };

  const submit = async (e: SubmitEvent) => {
    e.preventDefault();
    if (!ready()) return;
    setPairing(true);
    setError("");
    try {
      // Release builds also enforce the tailnet range in native code.
      await api.pair(code(), name().trim(), native ? macAddress(origin(), true) : undefined);
      props.onPaired();
    } catch (err) {
      setError(errorText(err));
      setPairing(false);
    }
  };

  return (
    <div class="pair">
      <form class="pair-card" onSubmit={submit}>
        <p class="wordmark">Grimoire</p>
        <h1>Pair this phone</h1>
        <p class="pair-lead">On your Mac, open Settings, choose Phone and select <strong>Show a pairing code</strong>.</p>
        <Show when={native}>
          <button class="ghost wide scan" type="button" disabled={pairing()} onClick={() => void scan()}>
            <svg width="22" height="22" viewBox="0 0 22 22" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
              <path d="M2 7V2h5m8 0h5v5M2 15v5h5m8 0h5v-5M5 11h12" />
            </svg>
            Scan QR code
          </button>
          <label class="field">
            <span>Mac address on Tailscale</span>
            <input type="text" inputmode="url" autocomplete="off" autocapitalize="none" spellcheck={false}
              placeholder="100.101.102.103" value={origin()} onInput={(e) => setOrigin(e.currentTarget.value)} />
          </label>
        </Show>
        <label class="field">
          <span>Code</span>
          <input
            class="code-input"
            inputmode="text"
            autocomplete="one-time-code"
            autocapitalize="characters"
            spellcheck={false}
            maxlength={8}
            placeholder="8 characters"
            value={code()}
            onInput={(e) => setCode(e.currentTarget.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8))}
          />
        </label>
        <label class="field">
          <span>Name for this phone</span>
          <input maxlength={60} placeholder="My phone" value={name()} onInput={(e) => setName(e.currentTarget.value)} />
        </label>
        {error() && (
          <p class="error-box" role="alert">
            {error()}
          </p>
        )}
        <button type="submit" class="primary wide" disabled={!ready()}>
          {pairing() ? "Pairing…" : "Pair"}
        </button>
        <p class="pair-note">Connect both devices to the same Tailscale network. Your agents and their accounts stay on your Mac.</p>
      </form>
    </div>
  );
}
