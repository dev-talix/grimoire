import { openUrl } from "@tauri-apps/plugin-opener";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { api, errorText, onEvent, onMountAsync, relativeTime, type OutsideAccess, type OutsideApp, type OutsideCode, type OutsideStatus } from "./api";
import { countdown } from "./linked";
import { ACCESS, accessLabel, GROK_BOT_PAGE, grokBotLink, grokBotMessage } from "./outside";
import { Page, Segmented, Toggle } from "./ui";

/** Settings > Outside agents: let apps like Grok Bot reach this Mac's familiars, and see which ones can. */
export default function OutsidePage() {
  const [status, setStatus] = createSignal<OutsideStatus | null>(null);
  const [error, setError] = createSignal("");
  const load = async () => {
    const shown = code();
    try {
      const next = await api.outsideStatus();
      setStatus(next);
      // Used, or replaced from another window.
      if (shown && code() === shown && next.codeExpiresAt !== shown.expiresAt) setCode(null);
    } catch (e) {
      setError(errorText(e));
    }
  };
  onMountAsync(async (keep) => {
    keep(await onEvent("outside_changed", () => void load()));
    await load();
  });

  const [now, setNow] = createSignal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(tick));

  const [busy, setBusy] = createSignal(false);
  /** Runs a change and shows its error. Returns whether it worked. */
  const act = async (change: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await change();
      await load();
      return true;
    } catch (e) {
      setError(errorText(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const [access, setAccess] = createSignal<OutsideAccess>("message");
  const [code, setCode] = createSignal<OutsideCode | null>(null);
  const left = () => {
    const live = code();
    return live ? countdown(live.expiresAt, now()) : null;
  };
  const showCode = (level: OutsideAccess) =>
    act(async () => {
      setCode(await api.outsideCode(level));
      setNow(Date.now());
    });
  const pickAccess = (next: OutsideAccess) => {
    setAccess(next);
    // The code on screen stands for the earlier choice. access() still reads as that one here.
    if (left()) void showCode(next);
  };

  const [copied, setCopied] = createSignal<"url" | "message" | null>(null);
  const copy = async (what: "url" | "message", text: string) => {
    await navigator.clipboard.writeText(text);
    setCopied(what);
  };
  const connectGrokBot = async (url: string) => {
    const message = grokBotMessage(url);
    const ready = await act(async () => {
      await copy("message", message);
      if (!left()) setCode(await api.outsideCode(access()));
      setNow(Date.now());
    });
    // Without the desktop app there's nothing to open the first link.
    if (ready) await openUrl(grokBotLink(message)).catch(() => openUrl(GROK_BOT_PAGE)).catch((e) => setError(errorText(e)));
  };

  const [confirming, setConfirming] = createSignal<string | null>(null);
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));
  const remove = (app: OutsideApp) => {
    clearTimeout(confirmTimer);
    if (confirming() !== app.id) {
      setConfirming(app.id);
      confirmTimer = window.setTimeout(() => setConfirming(null), 4000);
      return;
    }
    setConfirming(null);
    void act(() => api.outsideRemove(app.id));
  };

  const on = () => status()?.on ?? false;
  const publicUrl = () => status()?.publicUrl ?? null;
  const url = () => publicUrl() ?? status()?.localUrl ?? null;

  return (
    <Page title="Outside agents">
      <div class="settings">
        <p class="settings-intro">
          Let Grok Bot, Claude Code and other apps that take MCP servers message your familiars and read their replies. Each app signs in with a code you make here.
        </p>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Let outside agents in</div>
              <p class="settings-detail">Apps on this Mac can connect once you give them a code.</p>
            </div>
            <Toggle label="Let outside agents in" checked={on()} disabled={!status() || busy()} onChange={(next) => void act(() => api.outsideSetOn(next))} />
          </div>
          <Show when={on()}>
            <div class="list-row settings-row">
              <div class="list-main">
                <div class="list-title">Public address</div>
                <p class="settings-detail">
                  Cloud apps like Grok Bot need this. It puts Grimoire's sign-in page on the internet at this Mac's Tailscale name, through Tailscale Funnel. Nobody gets further
                  without a code.
                </p>
                <Show when={status()!.public && !publicUrl() && !status()!.problem}>
                  <p class="settings-detail" role="status">Opening the address…</p>
                </Show>
              </div>
              <Toggle label="Public address" checked={status()!.public} disabled={busy()} onChange={(next) => void act(() => api.outsideSetPublic(next))} />
            </div>
          </Show>
        </div>
        <Show when={error() || status()?.problem}>
          {(text) => (
            <p class="error-box settings-error" role="alert">
              {text()}
              <Show when={!error() && status()?.problemLink}>
                {(link) => (
                  <>
                    {" "}
                    <a href={link()} onClick={(e) => (e.preventDefault(), void openUrl(link()).catch((e) => setError(errorText(e))))}>
                      Open Tailscale
                    </a>
                  </>
                )}
              </Show>
            </p>
          )}
        </Show>

        <Show when={on() && url()}>
          {(address) => (
            <>
              <h2 class="section-title">Connect an app</h2>
              <div class="list">
                <div class="list-row settings-row outside-access">
                  <div class="list-main">
                    <div class="list-title">What it may do</div>
                    <p class="settings-detail">{ACCESS.find((a) => a.value === access())!.about}</p>
                  </div>
                  <Segmented label="What the next app may do" value={access()} options={ACCESS} onChange={pickAccess} />
                </div>
                <div class="list-row settings-row">
                  <div class="list-main">
                    <div class="list-title">Approval code</div>
                    <Show
                      when={code() && left()}
                      fallback={<p class="settings-detail">{code() ? "That code expired. Show a new one." : "The app's sign-in page asks for it. Each code lets in one app."}</p>}
                    >
                      <p class="pairing-code" aria-label={`Approval code ${code()!.code}`}>
                        {code()!.code}
                      </p>
                      <p class="settings-detail pairing-timer" role="timer">
                        Expires in {left()}
                      </p>
                      <p class="settings-detail">Type it on the page the app opens. Never send it in a chat.</p>
                    </Show>
                  </div>
                  <button type="button" class="ghost small" disabled={busy()} onClick={() => void showCode(access())}>
                    {code() && left() ? "New code" : "Show a code"}
                  </button>
                </div>
                <div class="list-row settings-row">
                  <div class="list-main">
                    <div class="list-title">Grok Bot</div>
                    <p class="settings-detail">
                      {!publicUrl()
                        ? "Grok Bot runs in the cloud, so turn on Public address first."
                        : copied() === "message"
                          ? "The setup message is copied. Send it to Grok Bot, open the sign-in link it gives you, and type the code."
                          : "Copies a setup message and opens Grok Bot. Send the message, open the sign-in link it gives you, and type the code."}
                    </p>
                  </div>
                  <button type="button" class="primary small" disabled={busy() || !publicUrl()} onClick={() => void connectGrokBot(publicUrl()!)}>
                    Connect Grok Bot
                  </button>
                </div>
                <div class="list-row settings-row">
                  <div class="list-main">
                    <div class="list-title">Other apps</div>
                    <p class="settings-detail">
                      Add this as an MCP server that signs in with OAuth: <code class="mcp-command">{address()}</code>
                    </p>
                  </div>
                  <button type="button" class="ghost small" onClick={() => void act(() => copy("url", address()))}>
                    {copied() === "url" ? "Copied" : "Copy address"}
                  </button>
                </div>
              </div>
            </>
          )}
        </Show>

        <Show when={on() || status()?.apps.length}>
          <h2 class="section-title">Connected apps</h2>
          <div class="list">
            <For
              each={status()?.apps ?? []}
              fallback={
                <div class="list-row">
                  <span class="list-main list-sub">No apps yet.</span>
                </div>
              }
            >
              {(app) => (
                <div class="list-row settings-row">
                  <div class="list-main">
                    <div class="list-title">{app.name}</div>
                    <div class="list-sub">
                      {app.host} · {accessLabel(app.access)} · {app.lastSeen ? `Used ${relativeTime(app.lastSeen, now())}` : "Not used yet"} · Until{" "}
                      {new Date(app.expiresAt).toLocaleDateString()}
                    </div>
                  </div>
                  <button type="button" class="ghost small danger" disabled={busy()} onClick={() => remove(app)}>
                    {confirming() === app.id ? "Click again to remove" : "Remove"}
                  </button>
                </div>
              )}
            </For>
          </div>
          <p class="hint settings-footnote">
            What an app reads leaves this Mac. Its messages and the replies show under Handoffs. Commands and files a familiar has to ask about still wait for you here. An app signs in
            again after 30 days.
          </p>
        </Show>
      </div>
    </Page>
  );
}
