import { createSignal, createStore, For, onSettled, Show } from "solid-js";
import { ComposeIcon } from "./icons";
import BotAvatar from "./BotAvatar";
import { inkFor } from "./avatar";
import { api, errorText, onEvent, onMountAsync, relativeTime, type Agent, type Draft } from "./api";
import { draftTitle, mailtoUrl, parseRecipients } from "./draftText";
import "./drafts.css";

type Edit = { to: string; subject: string; body: string };

// One copy per window, shared by the corner panel and the Inbox, so typing survives moving between them.
const [drafts, setDrafts] = createSignal<Draft[]>([]);
const [loaded, setLoaded] = createSignal(false);
const [loadError, setLoadError] = createSignal("");
// Edits live here by draft id, so a reload when another draft arrives keeps what the person typed.
const [edits, setEdits] = createStore<Record<string, Edit>>({});
const [status, setStatus] = createSignal<{ id: string; text: string; error?: boolean } | null>(null);
const [inboxShowing, setInboxShowing] = createSignal(0);
const arrivals = new Set<() => void>();
let known: Set<string> | null = null;
let latest = 0;

const waiting = () => drafts().filter((d) => d.state === "draft");

async function load() {
  const mine = ++latest;
  try {
    const list = await api.listDrafts();
    if (mine !== latest) return;
    const arrived = known !== null && list.some((d) => d.state === "draft" && !known?.has(d.id));
    known = new Set(list.map((d) => d.id));
    setDrafts(list);
    setLoadError("");
    setLoaded(true);
    if (arrived) arrivals.forEach((notify) => notify());
  } catch (e) {
    if (mine !== latest) return;
    setLoadError(errorText(e));
    setLoaded(true);
  }
}

/** The window's drafts, kept fresh while the calling component is mounted. */
export function createDrafts() {
  onMountAsync(async (keep) => {
    keep(await onEvent("drafts_changed", () => void load()));
    // A deleted familiar takes its drafts with it.
    keep(await onEvent("agents_changed", () => void load()));
    await load();
  });
  return { all: drafts, waiting, loaded, error: loadError, reload: load };
}

let openInboxDrafts: (() => void) | null = null;

/** While the Inbox shows drafts, the corner panel routes clicks to Inbox's Drafts filter so each draft has one place on screen. */
export function showDraftsInInbox(onSelectDrafts?: () => void) {
  onSettled(() => {
    setInboxShowing((n) => n + 1);
    if (onSelectDrafts) openInboxDrafts = onSelectDrafts;
    return () => {
      setInboxShowing((n) => n - 1);
      if (openInboxDrafts === onSelectDrafts) openInboxDrafts = null;
    };
  });
}

const original = (draft: Draft): Edit => ({ to: draft.to.join(", "), subject: draft.subject ?? "", body: draft.body });
const edit = (draft: Draft): Edit => edits[draft.id] ?? original(draft);
const edited = (draft: Draft) => {
  const e = edits[draft.id];
  const o = original(draft);
  return !!e && (e.to !== o.to || e.subject !== o.subject || e.body !== o.body);
};
const change = (draft: Draft, patch: Partial<Edit>) =>
  setEdits((all) => {
    if (!all[draft.id]) all[draft.id] = original(draft);
    Object.assign(all[draft.id], patch);
  });

const run = async (draft: Draft, action: () => Promise<string | void>) => {
  setStatus(null);
  try {
    const text = await action();
    if (text) setStatus({ id: draft.id, text });
  } catch (e) {
    setStatus({ id: draft.id, text: errorText(e), error: true });
  }
};

const copy = (draft: Draft) =>
  run(draft, async () => {
    await navigator.clipboard.writeText(edit(draft).body);
    return "Copied the message.";
  });

const openInMail = (draft: Draft) =>
  run(draft, async () => {
    const e = edit(draft);
    const { url, bodyIncluded } = mailtoUrl(parseRecipients(e.to), e.subject, e.body);
    if (!bodyIncluded) await navigator.clipboard.writeText(e.body);
    await api.openDraftLink(draft.id, url);
    return bodyIncluded ? "Opened in Mail. Mark it sent once you send it." : "The message is too long for a Mail link, so it's on your clipboard. Paste it in.";
  });

const openSlack = (draft: Draft) =>
  run(draft, async () => {
    await navigator.clipboard.writeText(edit(draft).body);
    await api.openDraftLink(draft.id, "slack://open");
    return "Copied, and opened Slack. Paste it where it goes.";
  });

const close = (draft: Draft, sent: boolean) =>
  run(draft, async () => {
    const e = edit(draft);
    await api.closeDraft(draft.id, sent, sent ? { to: parseRecipients(e.to), subject: draft.channel === "email" ? e.subject : null, body: e.body } : null);
    setEdits((all) => {
      delete all[draft.id];
    });
    await load();
  });

const kindText = (draft: Draft) => (draft.channel === "email" ? "an email" : draft.channel === "slack" ? "a Slack message" : "a post");

/**
 * One draft with its fields and actions. `inline` is the Inbox row: a preview that opens into the
 * fields, with the familiar named by the row's group instead of the card.
 */
export function DraftCard(props: { draft: Draft; agent?: Agent; inline?: boolean }) {
  const [open, setOpen] = createSignal(false);
  let body: HTMLTextAreaElement | undefined;
  const toggle = () => {
    const next = !open();
    setOpen(next);
    if (next) requestAnimationFrame(() => body?.focus());
  };
  const to = () => draftTitle(props.draft.channel, parseRecipients(edit(props.draft).to));
  const subject = () => (props.draft.channel === "email" ? edit(props.draft).subject.trim() : "");

  const fields = () => (
    <>
      <label class="draft-field">
        <span>{props.draft.channel === "post" ? "Where" : "To"}</span>
        <input value={edit(props.draft).to} onInput={(e) => change(props.draft, { to: e.currentTarget.value })} spellcheck={false} />
      </label>
      <Show when={props.draft.channel === "email"}>
        <label class="draft-field">
          <span>Subject</span>
          <input value={edit(props.draft).subject} onInput={(e) => change(props.draft, { subject: e.currentTarget.value })} />
        </label>
      </Show>
      <textarea ref={body} class="draft-body" aria-label="Message" value={edit(props.draft).body} onInput={(e) => change(props.draft, { body: e.currentTarget.value })} />
    </>
  );
  const hint = () => (
    <Show when={status()?.id === props.draft.id ? status() : null}>
      {(s) => (
        <p class={["draft-hint", { error: !!s().error }]} role={s().error ? "alert" : "status"}>
          {s().text}
        </p>
      )}
    </Show>
  );
  const discard = () => (
    <button class="ghost small" onClick={() => void close(props.draft, false)}>
      Discard
    </button>
  );
  const sendVia = () => (
    <>
      <Show when={props.draft.channel === "email"}>
        <button class="ghost small" onClick={() => void openInMail(props.draft)}>
          Open in Mail
        </button>
      </Show>
      <Show when={props.draft.channel === "slack"}>
        <button class="ghost small" onClick={() => void openSlack(props.draft)}>
          Open Slack
        </button>
      </Show>
      <button class="ghost small" onClick={() => void copy(props.draft)}>
        Copy
      </button>
    </>
  );
  const markSent = () => (
    <button class={props.inline ? "ghost small" : "primary small"} onClick={() => void close(props.draft, true)}>
      Mark sent
    </button>
  );

  return (
    <Show
      when={props.inline}
      fallback={
        <div
          class="draft"
          role="group"
          aria-label={draftTitle(props.draft.channel, props.draft.to)}
          style={props.agent ? { "--agent": props.agent.avatar.color, "--agent-ink": inkFor(props.agent.avatar.color) } : undefined}
        >
          <div class="draft-head">
            <Show when={props.agent}>{(a) => <BotAvatar avatar={a().avatar} size={28} mood="idle" />}</Show>
            <div>
              <p class="draft-title">
                {props.agent?.name ?? "A familiar"} drafted {kindText(props.draft)}
              </p>
              <Show when={props.draft.note}>
                <p class="draft-note">{props.draft.note}</p>
              </Show>
            </div>
          </div>
          {fields()}
          {hint()}
          <div class="draft-actions">
            {discard()}
            <span class="spacer" />
            {sendVia()}
            {markSent()}
          </div>
        </div>
      }
    >
      <div class="draft-inline">
        <div>
          <p class="inbox-title">{subject() || to()}</p>
          <Show when={props.draft.note}>
            <p class="inbox-detail">{props.draft.note}</p>
          </Show>
        </div>
        <Show when={open()} fallback={<p class="draft-preview">{edit(props.draft).body.replace(/\n{2,}/g, "\n").trim()}</p>}>
          {fields()}
        </Show>
        <p class="inbox-meta">
          <span class="inbox-kind">Draft</span>
          <Show when={subject()}> · {to()}</Show> · {relativeTime(props.draft.createdAt)}
          <Show when={edited(props.draft)}> · Edited</Show>
        </p>
        {hint()}
        <div class="draft-actions">
          <button class="primary small" aria-expanded={open() ? "true" : "false"} onClick={toggle}>
            {open() ? "Done" : "Edit"}
          </button>
          {sendVia()}
          <span class="spacer" />
          {markSent()}
          {discard()}
        </div>
      </div>
    </Show>
  );
}

/**
 * Messages familiars drafted for the person to send, in the bottom corner beside the sidebar. Grimoire
 * never sends them: the person opens them in Mail or copies them, then marks them sent or discards them.
 * Draft text is always shown as plain text.
 */
export default function Drafts(props: { agents: Agent[]; store: ReturnType<typeof createDrafts> }) {
  const store = props.store;
  const [open, setOpen] = createSignal(false);
  const [recent, setRecent] = createSignal(false);
  const closed = () => drafts().filter((d) => d.state !== "draft");

  onSettled(() => {
    const show = () => {
      if (inboxShowing()) return;
      setRecent(false);
      setOpen(true);
    };
    arrivals.add(show);
    return () => void arrivals.delete(show);
  });

  const agentOf = (draft: Draft) => props.agents.find((a) => a.id === draft.agentId);

  return (
    <Show when={drafts().length > 0}>
      <div class="drafts" role="region" aria-label="Drafts from familiars">
        <Show when={open() && !inboxShowing()}>
          <div class="drafts-panel">
            <div class="drafts-head">
              <span class="drafts-heading">{recent() ? "Recent drafts" : "Drafts to send"}</span>
              <span class="spacer" />
              <button class="ghost small" onClick={() => setRecent((r) => !r)}>
                {recent() ? "Waiting" : "Recent"}
              </button>
              <button class="ghost small" onClick={() => setOpen(false)}>
                Hide
              </button>
            </div>
            <Show when={store.error()}>
              <p class="error-box" role="alert">
                {store.error()}
              </p>
            </Show>
            <div class="drafts-list">
              <Show when={!recent()}>
                <Show when={waiting().length === 0}>
                  <p class="drafts-empty">Nothing waiting. Familiars' drafts show up here.</p>
                </Show>
                <For each={waiting()}>{(draft) => <DraftCard draft={draft} agent={agentOf(draft)} />}</For>
              </Show>
              <Show when={recent()}>
                <Show when={closed().length === 0}>
                  <p class="drafts-empty">No sent or discarded drafts yet.</p>
                </Show>
                <For each={closed()}>
                  {(draft) => (
                    <details class="draft-row">
                      <summary>
                        <Show when={agentOf(draft)}>{(a) => <BotAvatar avatar={a().avatar} size={18} alive={false} />}</Show>
                        <span class="draft-row-title">{draft.subject ?? draftTitle(draft.channel, draft.to)}</span>
                        <span class="draft-row-state">
                          {draft.state === "sent" ? "Sent" : "Discarded"} {relativeTime(draft.closedAt ?? draft.createdAt)}
                        </span>
                      </summary>
                      <p class="draft-row-to">{draftTitle(draft.channel, draft.to)}</p>
                      <pre class="draft-row-body">{draft.body}</pre>
                    </details>
                  )}
                </For>
              </Show>
            </div>
          </div>
        </Show>
        <button
          class={["nav-item", { active: open() && !inboxShowing() }]}
          aria-expanded={!inboxShowing() ? (open() ? "true" : "false") : undefined}
          onClick={() => (inboxShowing() ? openInboxDrafts?.() : setOpen((o) => !o))}
        >
          <ComposeIcon /> {waiting().length ? `${waiting().length} ${waiting().length === 1 ? "draft" : "drafts"} to send` : "Drafts"}
        </button>
      </div>
    </Show>
  );
}
