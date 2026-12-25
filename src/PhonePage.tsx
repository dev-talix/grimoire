import { createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, onEvent, onMountAsync, relativeTime, type CompanionStatus, type PairedPhone, type PhonePairingCode } from "./api";
import { countdown } from "./linked";
import { Page, Toggle } from "./ui";
import { BackgroundSection } from "./BackgroundSettings";
import { pairingLink } from "./phone/pairing";
import { pairingQR } from "./phone/qr";

/** Settings > Phone: pair a phone with the companion and see the phones paired with this Mac. */
export default function PhonePage() {
  const [status, setStatus] = createSignal<CompanionStatus | null>(null);
  const [loadError, setLoadError] = createSignal("");
  const load = async () => {
    const shown = pairing();
    try {
      const next = await api.companionStatus();
      setStatus(next);
      // Used, or replaced by a link an agent made.
      if (shown && pairing() === shown && next.pairingExpiresAt !== shown.expiresAt) setPairing(null);
      setLoadError("");
    } catch (e) {
      setLoadError(errorText(e));
    }
  };
  onMountAsync(async (keep) => {
    keep(await onEvent("companion_changed", () => void load()));
    await load();
  });

  const [now, setNow] = createSignal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(tick));

  const [pairing, setPairing] = createSignal<PhonePairingCode | null>(null);
  const [pairingError, setPairingError] = createSignal("");
  const [starting, setStarting] = createSignal(false);
  const left = () => {
    const code = pairing();
    return code ? countdown(code.expiresAt, now()) : null;
  };
  const [copied, setCopied] = createSignal(false);
  const copyLink = async () => {
    const code = pairing();
    if (!code) return;
    setPairingError("");
    try {
      await navigator.clipboard.writeText(pairingLink(url(), code.code, lan()));
      setCopied(true);
    } catch {
      setPairingError("Couldn't copy the pairing link. Try again.");
    }
  };
  const showCode = async () => {
    setStarting(true);
    setPairingError("");
    setCopied(false);
    try {
      setPairing(await api.companionStartPairing(local()));
      setNow(Date.now());
      void load();
    } catch (e) {
      setPairingError(errorText(e));
    } finally {
      setStarting(false);
    }
  };
  const local = () => status()?.localEnabled ?? false;
  const url = () => status()?.urls[0] ?? "";
  const lan = () => status()?.lan;
  const change = async (set: (enabled: boolean) => Promise<void>, enabled: boolean) => {
    setStarting(true);
    setPairingError("");
    try {
      await set(enabled);
      await load();
    } catch (e) {
      setPairingError(errorText(e));
    } finally {
      setStarting(false);
    }
  };

  const [sharing, setSharing] = createSignal(false);
  const share = async (phone: PairedPhone, kind: "brief" | "linked" | "summon", enabled: boolean) => {
    setSharing(true);
    setRemoveError("");
    try {
      if (kind === "linked") await api.companionLinkedChat(phone.id, enabled);
      else if (kind === "summon") await api.companionSummon(phone.id, enabled);
      else await api.companionShareBrief(phone.id, enabled);
      await load();
    } catch (e) {
      setRemoveError(errorText(e));
    } finally {
      setSharing(false);
    }
  };

  const [confirming, setConfirming] = createSignal<string | null>(null);
  const [removeError, setRemoveError] = createSignal("");
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));
  const remove = async (phone: PairedPhone) => {
    if (confirming() !== phone.id) {
      setConfirming(phone.id);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirming(null), 4000);
      return;
    }
    setConfirming(null);
    setRemoveError("");
    try {
      await api.companionRemove(phone.id);
      void load();
    } catch (e) {
      setRemoveError(errorText(e));
    }
  };

  return (
    <Page title="Phone">
      <div class="settings">
        <h2 class="section-title">Pair a phone</h2>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Local network</div>
              <p class="settings-detail">Connect directly over Wi-Fi or Ethernet. While pairing or paired, this Mac advertises a stable device ID on each private network it joins.</p>
            </div>
            <Toggle label="Allow local network connections" checked={local()} disabled={!status() || starting()} onChange={(on) => void change(api.companionSetLocal, on)} />
          </div>
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Pairing code</div>
              <Show
                when={pairing() && left()}
                fallback={
                  <p class="settings-detail">
                    {pairing()
                      ? "That code expired. Show a new one to pair a phone."
                      : local() ? "Pair once to use your local network here and Tailscale when you're away."
                      : "Use Tailscale on both devices. Turn on Local network to pair without it."}
                  </p>
                }
              >
                <div class="pairing-panel">
                  <Show when={url() || lan()}>
                    <div class="pairing-qr-frame">
                      <img class="pairing-qr" src={pairingQR(url(), pairing()!.code, lan())} alt="Scan this code with Grimoire on your phone" />
                    </div>
                  </Show>
                  <div class="pairing-panel-info">
                    <p class="pairing-code" aria-label={`Pairing code ${pairing()!.code}`}>
                      {pairing()!.code}
                    </p>
                    <p class="settings-detail pairing-timer" role="timer">
                      Expires in {left()}
                    </p>
                    <Show when={url() || lan()} fallback={<p class="settings-detail">Waiting for a network address on this Mac…</p>}>
                      <p class="settings-detail">In Grimoire on your phone, tap Scan QR code, then Pair. Or copy the pairing link and open it on your phone to connect.</p>
                      <Show when={url()}>
                        <p class="settings-detail">Manual pairing on Tailscale uses <code>{url()}</code>.</p>
                      </Show>
                    </Show>
                    <div class="pairing-actions">
                      <Show when={url() || lan()}>
                        <button type="button" class="ghost small" onClick={() => void copyLink()}>
                          {copied() ? "Link copied" : "Copy pairing link"}
                        </button>
                      </Show>
                      <button type="button" class="ghost small" disabled={!status() || starting()} onClick={() => void showCode()}>
                        New code
                      </button>
                    </div>
                  </div>
                </div>
              </Show>
            </div>
            <Show when={!(pairing() && left())}>
              <button type="button" class="primary small" disabled={!status() || starting()} onClick={() => void showCode()}>
                Show a pairing code
              </button>
            </Show>
          </div>
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Agent access</div>
              <p class="settings-detail">Let agents outside Grimoire, such as Claude Code, make pairing links and remove phones on this Mac, even while its screen is locked. Grimoire turns its own familiars away, but one you let run commands could get around that.</p>
              <Show when={status()?.mcpCommand}>
                {(command) => <p class="settings-detail">Add it to your agent as an MCP server: <code class="mcp-command">{command()}</code></p>}
              </Show>
            </div>
            <Toggle label="Let agents outside Grimoire pair and remove phones" checked={!!status()?.mcpCommand} disabled={!status() || starting()} onChange={(on) => void change(api.companionSetMcp, on)} />
          </div>
        </div>
        <Show when={status()?.listening}>
          <p class="hint settings-footnote" role="status">
            {lan() && url() ? "Local network and Tailscale are ready."
              : lan() ? "Local network only. Connect Tailscale on this Mac before pairing for access away from home."
              : local() && !status()?.error ? "Tailscale only. Join a private Wi-Fi or Ethernet network to enable local pairing." : "Tailscale only."}
          </p>
        </Show>
        <Show when={pairingError() || status()?.error || loadError()}>
          {(error) => (
            <p class="error-box settings-error" role="alert">
              {error()}
            </p>
          )}
        </Show>

        <h2 class="section-title">Paired phones</h2>
        <p class="settings-intro">Briefs can include email and Slack details. Summon creates familiars in new workspaces. Linked chat lets this phone read and send text on linked Macs. Enable both to summon there. Approvals stay on the home Mac.</p>
        <div class="list">
          <For
            each={status()?.phones ?? []}
            fallback={
              <div class="list-row">
                <span class="list-main list-sub">No phones yet.</span>
              </div>
            }
          >
            {(phone) => (
              <div class="list-row settings-row phone-row phone-access">
                <div class="list-main">
                  <div class="list-title">{phone.name}</div>
                  <div class="list-sub">{phone.lastSeen ? `Last seen ${relativeTime(phone.lastSeen, now())}` : "Not seen yet"}</div>
                </div>
                <div class="phone-row-controls">
                  <label class="phone-share phone-grant">
                    <span>Share brief</span>
                    <Toggle label={`Share today's brief with ${phone.name}`} checked={phone.shareBrief} disabled={sharing()}
                      onChange={(enabled) => void share(phone, "brief", enabled)} />
                  </label>
                  <label class="phone-share phone-grant">
                    <span>Linked chat</span>
                    <Toggle label={`Share linked chats with ${phone.name}`} checked={phone.linkedChat} disabled={sharing()}
                      onChange={(enabled) => void share(phone, "linked", enabled)} />
                  </label>
                  <label class="phone-share phone-grant">
                    <span>Summon</span>
                    <Toggle label={`Let ${phone.name} summon familiars`} checked={phone.summon} disabled={sharing()}
                      onChange={(enabled) => void share(phone, "summon", enabled)} />
                  </label>
                  <span class="phone-divider" aria-hidden="true" />
                  <button type="button" class="ghost small danger" onClick={() => void remove(phone)}>
                    {confirming() === phone.id ? "Click again to remove" : "Remove"}
                  </button>
                </div>
              </div>
            )}
          </For>
        </div>
        <Show when={removeError()}>
          <p class="error-box settings-error" role="alert">
            {removeError()}
          </p>
        </Show>
        <p class="hint settings-footnote">
          Grimoire listens while a code is active or a phone is paired. Keep this Mac awake and Grimoire running to stay connected.
        </p>
        <BackgroundSection />
      </div>
    </Page>
  );
}
