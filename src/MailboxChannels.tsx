import { emit } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { errorText, onMountAsync } from "./api";
import { accountLine, mailbox, type MailboxItem, type MailboxSource, type MailboxStatus } from "./mailbox";

const NAMES: Record<MailboxSource, string> = { gmail: "Gmail", slack: "Slack" };

/** Settings > Channels: read-only Gmail and Slack sources for the daily brief. */
export default function MailboxChannels() {
  const [status, setStatus] = createSignal<MailboxStatus | null>(null);
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal<MailboxSource | null>(null);
  const [preview, setPreview] = createSignal<{ source: MailboxSource; items: MailboxItem[] } | null>(null);

  onMountAsync(async () => {
    try {
      setStatus(await mailbox.status());
    } catch (e) {
      setError(errorText(e));
    }
  });

  /** Runs one action for `source`, showing its error, one at a time. */
  const act = async (source: MailboxSource, action: () => Promise<void>) => {
    if (busy()) return;
    setError("");
    setBusy(source);
    try {
      await action();
    } catch (e) {
      setError(`${NAMES[source]}: ${errorText(e)}`);
    }
    setBusy(null);
  };

  const cancelSignIn = () => void emit("cancel_gmail_sign_in").catch((e) => setError(errorText(e)));
  onCleanup(() => {
    if (signingIn) cancelSignIn();
  });
  let signingIn = false;
  const [clientId, setClientId] = createSignal("");
  const [clientSecret, setClientSecret] = createSignal("");
  const connectGmail = (e: SubmitEvent) => {
    e.preventDefault();
    void act("gmail", async () => {
      signingIn = true;
      try {
        setStatus(await mailbox.connectGmail(clientId(), clientSecret()));
        setClientId("");
        setClientSecret("");
      } finally {
        signingIn = false;
      }
    });
  };

  const [token, setToken] = createSignal("");
  const connectSlack = (e: SubmitEvent) => {
    e.preventDefault();
    void act("slack", async () => {
      setStatus(await mailbox.connectSlack(token()));
      setToken("");
    });
  };

  const showPreview = (source: MailboxSource) =>
    act(source, async () => {
      setPreview(null);
      setPreview({ source, items: await mailbox.preview(source) });
    });

  const [confirming, setConfirming] = createSignal<MailboxSource | null>(null);
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));
  /** Disconnects on the second click within 4 seconds. */
  const disconnect = (source: MailboxSource) => {
    if (confirming() !== source) {
      setConfirming(source);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirming(null), 4000);
      return;
    }
    setConfirming(null);
    if (preview()?.source === source) setPreview(null);
    void act(source, async () => void setStatus(await mailbox.disconnect(source)));
  };

  const line = (source: MailboxSource) => {
    const account = status()?.[source];
    return account ? accountLine(account) : "";
  };

  const Connected = (props: { source: MailboxSource }) => (
    <>
      <div class="list-row settings-row">
        <div class="list-main">
          <div class="list-title">{NAMES[props.source]}</div>
          <div class="list-sub">Connected as {line(props.source)}</div>
        </div>
        <button type="button" class="ghost small" disabled={busy() !== null} onClick={() => void showPreview(props.source)}>
          {busy() === props.source ? "Reading…" : "Preview"}
        </button>
        <button type="button" class="ghost small danger" disabled={busy() !== null} onClick={() => disconnect(props.source)}>
          {confirming() === props.source ? "Click again to disconnect" : "Disconnect"}
        </button>
      </div>
      <Show when={preview()?.source === props.source && preview()}>
        {(shown) => (
          <div class="list-row settings-row">
            <div class="list-main">
              <Show when={shown().items.length > 0} fallback={<p class="settings-detail">Nothing new right now.</p>}>
                <For each={shown().items}>
                  {(item) => (
                    <p class="settings-detail">
                      <Show when={item.url} fallback={<strong>{item.title}</strong>}>
                        {(url) => (
                          <a href={url()} onClick={(e) => (e.preventDefault(), void openUrl(url()).catch((error) => setError(errorText(error))))}>
                            {item.title}
                          </a>
                        )}
                      </Show>
                      {" · "}
                      {item.detail}
                    </p>
                  )}
                </For>
              </Show>
            </div>
          </div>
        )}
      </Show>
    </>
  );

  return (
    <>
      <h2 class="section-title">Brief sources</h2>
      <p class="settings-detail mailbox-intro">Preview unread Gmail subjects and senders or recent Slack mentions. Choose sources on Home to include them in your brief. Grimoire can only read here.</p>
      <div class="list mailbox-list">
        <Show
          when={status()?.gmail}
          fallback={
            <form class="list-row link-form" onSubmit={connectGmail}>
              <label class="field">
                <span>Gmail OAuth client ID</span>
                <input value={clientId()} onInput={(e) => setClientId(e.currentTarget.value)} placeholder="….apps.googleusercontent.com" autocomplete="off" spellcheck={false} />
              </label>
              <label class="field">
                <span>Client secret</span>
                <input type="password" value={clientSecret()} onInput={(e) => setClientSecret(e.currentTarget.value)} autocomplete="off" spellcheck={false} />
              </label>
              <button type="submit" class="ghost small" disabled={busy() !== null || !clientId().trim() || !clientSecret().trim()}>
                {busy() === "gmail" ? "Finish in your browser…" : "Sign in with Google"}
              </button>
              <Show when={busy() === "gmail"}>
                <button type="button" class="ghost small" onClick={cancelSignIn}>Cancel sign-in</button>
              </Show>
            </form>
          }
        >
          <Connected source="gmail" />
        </Show>
        <Show
          when={status()?.slack}
          fallback={
            <form class="list-row link-form" onSubmit={connectSlack}>
              <label class="field">
                <span>Slack user token</span>
                <input type="password" value={token()} onInput={(e) => setToken(e.currentTarget.value)} placeholder="xoxp-…" autocomplete="off" spellcheck={false} />
              </label>
              <button type="submit" class="ghost small" disabled={busy() !== null || !token().trim()}>
                {busy() === "slack" ? "Checking…" : "Connect Slack"}
              </button>
            </form>
          }
        >
          <Connected source="slack" />
        </Show>
      </div>
      <Show when={error()}>
        {(text) => (
          <p class="error-box settings-error" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <div class="mailbox-guides">
        <details>
          <summary>Set up Gmail</summary>
          <ol>
            <li>Enable the Gmail API in your Google Cloud project.</li>
            <li>Add yourself as a test user and request only <code>gmail.metadata</code> on the consent screen.</li>
            <li>Create a Desktop app OAuth client. Enter its ID and secret above, then sign in. Test accounts may need to reconnect after seven days.</li>
          </ol>
          <button class="ghost small" onClick={() => void openUrl("https://console.cloud.google.com/apis/library/gmail.googleapis.com").catch((e) => setError(errorText(e)))}>Open Google Cloud</button>
        </details>
        <details>
          <summary>Set up Slack</summary>
          <ol>
            <li>Create a Slack app in the workspace you want to check.</li>
            <li>Under OAuth & Permissions, add only <code>search:read</code> to User Token Scopes. Leave token rotation off.</li>
            <li>Install the app and paste the User OAuth Token that starts with <code>xoxp-</code>.</li>
          </ol>
          <button class="ghost small" onClick={() => void openUrl("https://api.slack.com/apps").catch((e) => setError(errorText(e)))}>Open Slack apps</button>
        </details>
      </div>
      <p class="hint settings-footnote">Credentials stay in Keychain. Disconnect removes them from this Mac. Revoke access with Google or Slack to end the grant.</p>
    </>
  );
}
