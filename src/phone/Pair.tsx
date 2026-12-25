import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { companion, errorText, usedCode } from "./api";
import { device, native, onBack, setCanGoBack } from "./native";
import { macAddress, parsePairing, parsePairingLink, type Pairing, type Mode } from "./pairing";

export function RouteChoice(props: { mode: Mode; disabled: boolean; select: (mode: Mode) => void }) {
  return (
    <label class="field">
      <span>Connection</span>
      <select value={props.mode} disabled={props.disabled} onChange={(event) => props.select(event.currentTarget.value as Mode)}>
        <option value="auto">Automatic</option>
        <option value="lan">Local network only</option>
        <option value="tailscale">Tailscale only</option>
      </select>
    </label>
  );
}

export default function Pair(props: { onPaired: (id?: string) => void; onCancel?: () => void; link?: { url: string } }) {
  const api = companion();
  const [code, setCode] = createSignal("");
  const [name, setName] = createSignal(native ? "My phone" : "");
  const [origin, setOrigin] = createSignal("");
  const [scanned, setScanned] = createSignal<Pairing>();
  const [manual, setManual] = createSignal(!native);
  const [mode, setMode] = createSignal<Mode>("auto");
  const [error, setError] = createSignal("");
  const [pairing, setPairing] = createSignal(false);
  if (props.onCancel) {
    setCanGoBack(true);
    onCleanup(onBack(() => {
      if (!pairing()) props.onCancel?.();
      return true;
    }));
  }
  const ready = () => name().trim().length > 0 && !pairing() && (!!scanned() ||
    (manual() && code().length === 8 && (!native || origin().trim().length > 0)));

  const adopt = (result: Pairing) => {
    const route = result.lan ? result.origin ? "auto" : "lan" : "tailscale";
    setScanned(result);
    setManual(false);
    setMode(route);
    return route;
  };

  const connect = async (qr: Pairing | undefined, route: Mode) => {
    setPairing(true);
    setError("");
    try {
      const id = qr ? await api.pair(qr.code, name().trim() || "My phone", qr.origin, qr.lan, route)
        : await api.pair(code(), name().trim(), native ? macAddress(origin(), true) : undefined, undefined, "tailscale");
      props.onPaired(id);
    } catch (err) {
      setError(errorText(err));
      setPairing(false);
    }
  };

  // Opening a link from the Mac connects without another tap. If that fails, the form stays filled in.
  createEffect(
    () => props.link,
    (link) => {
      if (!link || pairing()) return;
      try {
        const result = parsePairingLink(link.url, usedCode());
        void connect(result, adopt(result));
      } catch (err) {
        setScanned(undefined);
        setError(errorText(err));
      }
    },
  );

  const scan = async () => {
    setPairing(true);
    setError("");
    try {
      adopt(parsePairing(await device<string>("scan")));
    } catch (err) {
      setScanned(undefined);
      setError(errorText(err));
    } finally {
      setPairing(false);
    }
  };

  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    if (ready()) void connect(scanned(), mode());
  };

  return (
    <div class="pair">
      <form class="pair-card" onSubmit={submit}>
        <div class="pair-brand">
          <span class="pair-seal" aria-hidden="true">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z" />
            </svg>
          </span>
          <p class="wordmark">Grimoire</p>
        </div>
        <div class="pair-header">
          <h1>{props.onCancel ? "Pair another Mac" : "Pair this phone"}</h1>
          <p class="pair-lead">On your Mac, open Settings, choose Phone and select <strong>Show a pairing code</strong>.</p>
        </div>
        <div class="card pair-surface">
          <Show when={native}>
            <button class={scanned() || manual() ? "ghost wide scan" : "primary wide scan"} type="button" disabled={pairing()} onClick={() => void scan()}>
              <svg width="20" height="20" viewBox="0 0 22 22" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
                <path d="M2 7V2h5m8 0h5v5M2 15v5h5m8 0h5v-5M5 11h12" />
              </svg>
              {scanned() ? "Scan again" : "Scan QR code"}
            </button>
            <Show when={!manual()}>
              <Show when={!scanned()}>
                <button type="button" class="ghost wide" disabled={pairing()} onClick={() => { setManual(true); setError(""); }}>
                  Enter Tailscale details
                </button>
              </Show>
              <Show when={scanned()?.lan && scanned()?.origin}>
                <RouteChoice mode={mode()} disabled={pairing()} select={setMode} />
              </Show>
              <p class="row-note" role="status">{!scanned() || mode() === "auto"
                ? "Grimoire uses your local network first and tries Tailscale when you're away."
                : mode() === "lan" ? "Local network only. Keep both devices on the same network."
                : "Tailscale only. Connect both devices to the same Tailscale network."}</p>
            </Show>
          </Show>
          <Show when={manual()}>
            <Show when={native}>
              <label class="field">
                <span>Mac address on Tailscale</span>
                <input type="text" inputmode="url" autocomplete="off" autocapitalize="none" spellcheck={false}
                  placeholder="100.101.102.103" value={origin()} onInput={(e) => setOrigin(e.currentTarget.value)} />
              </label>
            </Show>
            <label class="field">
              <span>Pairing code</span>
              <input
                class="code-input"
                inputmode="text"
                autocomplete="one-time-code"
                autocapitalize="characters"
                spellcheck={false}
                maxlength={8}
                placeholder="8-character code"
                value={code()}
                onInput={(e) => setCode(e.currentTarget.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8))}
              />
            </label>
          </Show>
          <Show when={manual() || scanned()}>
            <label class="field">
              <span>Name for this phone</span>
              <input maxlength={60} placeholder="My phone" value={name()} onInput={(e) => setName(e.currentTarget.value)} />
            </label>
            <button type="submit" class="primary wide" disabled={!ready()}>
              {pairing() ? "Pairing…" : "Pair"}
            </button>
          </Show>
          <Show when={error()}>
            <p class="error-box" role="alert">{error()}</p>
          </Show>
        </div>
        <Show when={props.onCancel}>
          <button type="button" class="ghost wide" disabled={pairing()} onClick={props.onCancel}>Cancel</button>
        </Show>
        <p class="pair-note">{manual() ? "For manual pairing, turn on Tailscale on both devices. " : ""}Your familiars and accounts stay on your Mac.</p>
      </form>
    </div>
  );
}
