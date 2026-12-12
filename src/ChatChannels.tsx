import { Portal } from "@solidjs/web";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { errorText, onMountAsync } from "./api";
import {
  chatChannels,
  destinationLine,
  outcomeText,
  routeButton,
  routesFor,
  TEXT_LIMITS,
  type ChatChannelsStatus,
  type ChatDestination,
  type ChatMessage,
  type ChatRoute,
} from "./chatSends";
import { ConfirmAction } from "./Shield";
import "./chatSends.css";

/** Settings > Channels: Discord webhooks and WhatsApp contacts. Every message waits for the person to read and confirm it. */
export default function ChatChannels(props: { pending: HTMLElement }) {
  const [status, setStatus] = createSignal<ChatChannelsStatus | null>(null);
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);

  const load = async () => {
    try {
      setStatus(await chatChannels.status());
    } catch (e) {
      setError(errorText(e));
    }
  };
  onMountAsync(async (keep) => {
    keep(await listen("chat_channels_changed", () => void load()));
    await load();
  });

  /** Runs one action at a time and shows its error. Returns whether it worked. */
  const act = async (action: () => Promise<ChatChannelsStatus>) => {
    if (busy()) return false;
    setError("");
    setBusy(true);
    try {
      setStatus(await action());
      return true;
    } catch (e) {
      setError(errorText(e));
      void load();
      return false;
    } finally {
      setBusy(false);
    }
  };

  // Removing a destination or discarding a draft takes a second click.
  const [confirming, setConfirming] = createSignal("");
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));
  const twice = (key: string, then: () => void) => {
    if (confirming() !== key) {
      setConfirming(key);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirming(""), 4000);
      return;
    }
    setConfirming("");
    then();
  };

  const destination = (id: string) => status()?.destinations.find((d) => d.id === id);
  const waiting = () => status()?.messages.filter((m) => m.state === "waiting" || m.state === "sending") ?? [];
  const recent = () => status()?.messages.filter((m) => m.state !== "waiting" && m.state !== "sending") ?? [];

  const [hookUrl, setHookUrl] = createSignal("");
  const [hookName, setHookName] = createSignal("");
  const addDiscord = async (e: SubmitEvent) => {
    e.preventDefault();
    if (await act(() => chatChannels.addDiscord(hookUrl(), hookName()))) {
      setHookUrl("");
      setHookName("");
    }
  };

  const [contactName, setContactName] = createSignal("");
  const [contactNumber, setContactNumber] = createSignal("");
  const addWhatsapp = async (e: SubmitEvent) => {
    e.preventDefault();
    if (await act(() => chatChannels.addWhatsapp(contactName(), contactNumber()))) {
      setContactName("");
      setContactNumber("");
    }
  };

  const [phoneId, setPhoneId] = createSignal("");
  const [apiToken, setApiToken] = createSignal("");
  const connectApi = async (e: SubmitEvent) => {
    e.preventDefault();
    if (await act(() => chatChannels.connectWhatsappApi(phoneId(), apiToken()))) {
      setPhoneId("");
      setApiToken("");
    }
  };

  const [to, setTo] = createSignal("");
  const [draft, setDraft] = createSignal("");
  const compose = async (e: SubmitEvent) => {
    e.preventDefault();
    const target = to() || status()?.destinations[0]?.id || "";
    if (await act(() => chatChannels.compose(target, draft()))) setDraft("");
  };

  const [editing, setEditing] = createSignal<{ id: string; text: string } | null>(null);
  const saveEdit = async () => {
    const edit = editing();
    if (edit && (await act(() => chatChannels.edit(edit.id, edit.text)))) setEditing(null);
  };

  const [review, setReview] = createSignal<{ message: ChatMessage; target: ChatDestination; route: ChatRoute } | null>(null);
  const send = () => {
    const pending = review();
    if (!pending || busy()) return;
    setReview(null);
    const { message, route } = pending;
    void act(() => chatChannels.confirm(message.id, message.destinationId, message.text, route));
  };

  const open = (url: string) => void openUrl(url).catch((e) => setError(errorText(e)));

  const Waiting = (props: { message: ChatMessage }) => {
    const m = () => props.message;
    const target = () => destination(m().destinationId);
    const limit = () => TEXT_LIMITS[target()?.service ?? "discord"];
    return (
      <div class="list-row chat-send" aria-label={`Message waiting for ${target()?.label ?? "a removed destination"}`}>
        <div class="chat-send-head">
          <div class="list-title">To {target() ? destinationLine(target()!) : "a removed destination"}</div>
          <div class="list-sub">{m().from ? `Prepared by ${m().from}` : "Written by you"}</div>
          <Show when={m().note}>{(note) => <p class="settings-detail">{note()}</p>}</Show>
        </div>
        <Show
          when={editing()?.id === m().id && editing()}
          fallback={
            <pre class="chat-send-text" aria-label="Exact text that will be sent">
              {m().text}
            </pre>
          }
        >
          {(edit) => (
            <>
              <textarea class="chat-send-edit" value={edit().text} onInput={(e) => setEditing({ id: m().id, text: e.currentTarget.value })} aria-label="Message text" />
              <div class="list-sub">
                {edit().text.trim().length} of {limit()} characters
              </div>
            </>
          )}
        </Show>
        <Show when={m().error}>
          {(text) => (
            <p class="error-box" role="alert">
              {text()}
            </p>
          )}
        </Show>
        <div class="chat-send-actions">
          <Show
            when={editing()?.id === m().id}
            fallback={
              <>
                <Show when={target()}>
                  {(t) => (
                    <For each={routesFor(t(), !!status()?.whatsappApi)}>
                      {(route) => {
                        const button = () => routeButton(route, t());
                        return (
                          <button type="button" class="ghost small" disabled={busy() || m().state === "sending"} onClick={() => setReview({ message: m(), target: t(), route })}>
                            {m().state === "sending" ? "Sending…" : button().label}
                          </button>
                        );
                      }}
                    </For>
                  )}
                </Show>
                <button type="button" class="ghost small" disabled={busy() || m().state === "sending"} onClick={() => setEditing({ id: m().id, text: m().text })}>
                  Edit
                </button>
                <button type="button" class="ghost small danger" disabled={busy() || m().state === "sending"} onClick={() => twice(`discard:${m().id}`, () => void act(() => chatChannels.discard(m().id)))}>
                  {confirming() === `discard:${m().id}` ? "Click again to discard" : "Discard"}
                </button>
              </>
            }
          >
            <button type="button" class="ghost small" disabled={busy()} onClick={() => void saveEdit()}>
              Save edit
            </button>
            <button type="button" class="ghost small" onClick={() => setEditing(null)}>
              Cancel
            </button>
          </Show>
        </div>
      </div>
    );
  };

  return (
    <>
      <Show when={review()}>
        {(pending) => (
          <ConfirmAction title={routeButton(pending().route, pending().target).confirm}
            detail={destinationLine(pending().target)} text={pending().message.text}
            action={pending().route === "app" ? "Open WhatsApp" : "Send now"}
            onCancel={() => setReview(null)} onConfirm={send} />
        )}
      </Show>
      <h2 class="section-title">Discord and WhatsApp</h2>
      <p class="settings-detail mailbox-intro">
        Send messages to a Discord channel or a WhatsApp contact you add here. Nothing goes out until you read the exact text and where it goes, then
        confirm it. Familiars can prepare messages but never send them. Grimoire can't read Discord or WhatsApp.
      </p>

      <Show when={waiting().length > 0}>
        <Portal mount={props.pending}>
          <h2 class="section-title">Waiting for you</h2>
          <div class="list chat-send-list">
            <For each={waiting()}>{(message) => <Waiting message={message} />}</For>
          </div>
        </Portal>
      </Show>

      <div class="list mailbox-list">
        <For each={status()?.destinations ?? []}>
          {(d) => (
            <div class="list-row settings-row">
              <div class="list-main">
                <div class="list-title">{d.label}</div>
                <div class="list-sub">{destinationLine(d)}</div>
              </div>
              <button type="button" class="ghost small danger" disabled={busy()} onClick={() => twice(`remove:${d.id}`, () => void act(() => chatChannels.remove(d.id)))}>
                {confirming() === `remove:${d.id}` ? "Click again to remove" : "Remove"}
              </button>
            </div>
          )}
        </For>

        <Show when={(status()?.destinations.length ?? 0) > 0}>
          <form class="list-row link-form" onSubmit={compose}>
            <label class="field">
              <span>To</span>
              <select value={to() || status()?.destinations[0]?.id} onChange={(e) => setTo(e.currentTarget.value)}>
                <For each={status()?.destinations ?? []}>{(d) => <option value={d.id}>{destinationLine(d)}</option>}</For>
              </select>
            </label>
            <label class="field chat-send-compose">
              <span>Message</span>
              <textarea value={draft()} onInput={(e) => setDraft(e.currentTarget.value)} placeholder="Write a message, then review it before it goes out." />
            </label>
            <button type="submit" class="ghost small" disabled={busy() || !draft().trim()}>
              Review before sending
            </button>
          </form>
        </Show>

        <form class="list-row link-form" onSubmit={addDiscord}>
          <label class="field">
            <span>Discord webhook URL</span>
            <input type="password" value={hookUrl()} onInput={(e) => setHookUrl(e.currentTarget.value)} placeholder="https://discord.com/api/webhooks/…" autocomplete="off" spellcheck={false} />
          </label>
          <label class="field">
            <span>Name (optional)</span>
            <input value={hookName()} onInput={(e) => setHookName(e.currentTarget.value)} placeholder="Team chat" autocomplete="off" />
          </label>
          <button type="submit" class="ghost small" disabled={busy() || !hookUrl().trim()}>
            Add webhook
          </button>
        </form>

        <form class="list-row link-form" onSubmit={addWhatsapp}>
          <label class="field">
            <span>WhatsApp contact</span>
            <input value={contactName()} onInput={(e) => setContactName(e.currentTarget.value)} placeholder="Mom" autocomplete="off" />
          </label>
          <label class="field">
            <span>Number with country code</span>
            <input value={contactNumber()} onInput={(e) => setContactNumber(e.currentTarget.value)} placeholder="+44 7700 900123" autocomplete="off" spellcheck={false} />
          </label>
          <button type="submit" class="ghost small" disabled={busy() || !contactName().trim() || !contactNumber().trim()}>
            Add contact
          </button>
        </form>

        <Show
          when={status()?.whatsappApi}
          fallback={
            <form class="list-row link-form" onSubmit={connectApi}>
              <label class="field">
                <span>Cloud API phone number ID (optional)</span>
                <input value={phoneId()} onInput={(e) => setPhoneId(e.currentTarget.value)} placeholder="106540352242922" autocomplete="off" spellcheck={false} />
              </label>
              <label class="field">
                <span>Access token</span>
                <input type="password" value={apiToken()} onInput={(e) => setApiToken(e.currentTarget.value)} placeholder="EAA…" autocomplete="off" spellcheck={false} />
              </label>
              <button type="submit" class="ghost small" disabled={busy() || !phoneId().trim() || !apiToken().trim()}>
                Connect Cloud API
              </button>
            </form>
          }
        >
          {(api) => (
            <div class="list-row settings-row">
              <div class="list-main">
                <div class="list-title">WhatsApp Cloud API</div>
                <div class="list-sub">Sends from {[api().name, api().number].filter(Boolean).join(", ") || `phone number ID ${api().phoneNumberId}`}</div>
              </div>
              <button type="button" class="ghost small danger" disabled={busy()} onClick={() => twice("api", () => void act(chatChannels.disconnectWhatsappApi))}>
                {confirming() === "api" ? "Click again to disconnect" : "Disconnect"}
              </button>
            </div>
          )}
        </Show>
      </div>

      <Show when={error()}>
        {(text) => (
          <p class="error-box settings-error" role="alert">
            {text()}
          </p>
        )}
      </Show>

      <Show when={recent().length > 0}>
        <details class="mailbox-guides">
          <summary>Recent messages</summary>
          <For each={recent()}>
            {(m) => (
              <p class="settings-detail">
                <strong>{outcomeText(m)}</strong> · {destination(m.destinationId)?.label ?? "Removed destination"} · {m.text.split("\n")[0]}
              </p>
            )}
          </For>
        </details>
      </Show>

      <div class="mailbox-guides">
        <details>
          <summary>Set up a Discord webhook</summary>
          <ol>
            <li>In your Discord server, open the channel's settings, then Integrations, Webhooks. You need Manage Webhooks there.</li>
            <li>Make a webhook, then use Copy Webhook URL and paste it above. Anyone with that URL can post to the channel, so Grimoire keeps it in Keychain.</li>
            <li>Messages use the webhook’s name. Mentions don’t ping anyone.</li>
          </ol>
        </details>
        <details>
          <summary>How WhatsApp sending works</summary>
          <ol>
            <li>Open in WhatsApp fills in the message in a chat with the contact. You press send in WhatsApp, from your own account.</li>
            <li>
              To send directly instead, set up a WhatsApp Business number in Meta's developer dashboard and paste its phone number ID and an access token.
              It can't be the number you use in the WhatsApp app. A test number reaches only recipients you add in the dashboard.
            </li>
            <li>
              WhatsApp takes free text only within 24 hours of the contact's last message to that business number. Meta reports later delivery
              failures only to a public webhook, which Grimoire doesn't run, so "Sent" means Meta accepted the message.
            </li>
          </ol>
          <button class="ghost small" onClick={() => open("https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started")}>
            Open Meta's guide
          </button>
        </details>
      </div>
    </>
  );
}
