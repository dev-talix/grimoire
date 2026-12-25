import { Show } from "solid-js";
import { errorText } from "./api";
import { pairingLink, parsePairingLink, type Pairing } from "./pairing";
import { pairingQR } from "./qr";

/** The web page behind a pairing link: a phone opens Grimoire from it, a computer shows the code to scan. */
export default function OpenInApp() {
  let pairing: Pairing | undefined;
  let error = "";
  try {
    pairing = parsePairingLink("grimoire://pair?p=" + location.hash.slice(1));
  } catch (err) {
    error = errorText(err);
  }
  const phone = matchMedia("(pointer: coarse)").matches;
  return (
    <main class="pair">
      <div class="pair-card">
        <div class="pair-header">
          <h1>Pair with Grimoire</h1>
          <Show when={pairing}>
            <p class="pair-lead">{phone
              ? "Open the app to pair this phone with your Mac. Continue only if you asked for this link."
              : "In Grimoire on your phone, tap Scan QR code. Or open this link on the phone."}</p>
          </Show>
        </div>
        <Show when={pairing} fallback={<p class="error-box" role="alert">{error}</p>}>
          {(found) => (
            <Show when={phone} fallback={<img class="pair-qr" src={pairingQR(found().origin, found().code, found().lan)} alt="Scan this code with Grimoire on your phone" />}>
              <a class="primary pair-open" href={pairingLink(found().origin, found().code, found().lan)}>Open Grimoire</a>
            </Show>
          )}
        </Show>
        <p class="pair-note">The link works once, for 10 minutes. You need the Grimoire app and Tailscale on the phone.</p>
      </div>
    </main>
  );
}
