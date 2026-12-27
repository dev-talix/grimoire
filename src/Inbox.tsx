import { createSignal, For, onSettled, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import { api, errorText, onEvent, onMountAsync, relativeTime, type Agent, type ApprovalDecision, type InboxItem } from "./api";
import { inkFor } from "./avatar";
import { createDrafts, DraftCard, showDraftsInInbox } from "./Drafts";
import { draftTitle } from "./draftText";
import { FILTERS, filterCounts, groupByFamiliar, isApproval, optionsInOrder, type InboxFilter } from "./inboxList";
import { Shield } from "./Shield";
import { EmptyState, Page } from "./ui";
import "./inbox.css";

/** The inbox list, kept fresh by the events that change it. */
export function createInbox() {
  const [items, setItems] = createSignal<InboxItem[]>([]);
  const [loaded, setLoaded] = createSignal(false);
  const [error, setError] = createSignal("");
  const drafts = createDrafts();
  let revision = 0;
  const reload = () => {
    const version = ++revision;
    return api.inbox().then(
      (list) => {
        if (version !== revision) return;
        setItems(list);
        setError("");
        setLoaded(true);
      },
      (e) => {
        if (version !== revision) return;
        setError(errorText(e));
        setLoaded(true);
      },
    );
  };
  onMountAsync(async (keep) => {
    for (const name of ["inbox_changed", "approval_requested", "approval_closed", "agents_changed"] as const) {
      keep(await onEvent(name, () => void reload()));
    }
    await reload();
  });
  const count = () => items().length + drafts.waiting().length;
  const drop = (id: string) => {
    ++revision;
    setItems((list) => list.filter((i) => i.id !== id));
  };
  return { items, loaded, error, reload, drop, drafts, count };
}

type InboxProps = { inbox: ReturnType<typeof createInbox>; agents: Agent[]; onOpenAgent: (id: string) => void };

export function InboxLink(props: { count: number; active: boolean; onClick: () => void }) {
  return (
    <button
      class={["nav-item", { active: props.active }]}
      aria-current={props.active ? "page" : undefined}
      aria-label={props.count ? `Inbox, ${props.count} waiting` : "Inbox"}
      title="Inbox"
      onClick={props.onClick}
    >
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M2.5 9.5 4.2 3.4a.8.8 0 0 1 .8-.6h6a.8.8 0 0 1 .8.6l1.7 6.1V13a.5.5 0 0 1-.5.5H3a.5.5 0 0 1-.5-.5z" />
        <path d="M2.5 9.5h3l.8 1.6h3.4l.8-1.6h3" />
      </svg>
      <span>Inbox</span>
      <Show when={props.count}>
        <span class="inbox-badge">{props.count}</span>
      </Show>
    </button>
  );
}

/** Every familiar's open questions, pending approvals, and drafts to send, each answered in place. */
export default function InboxPage(props: InboxProps) {
  return (
    <Page title="Inbox">
      <InboxList inbox={props.inbox} agents={props.agents} onOpenAgent={props.onOpenAgent} />
    </Page>
  );
}

const EMPTY: Record<InboxFilter, { title: string; body: string }> = {
  all: {
    title: "Nothing to decide",
    body: "When a familiar asks you something, needs your OK, or drafts a message for you, it shows up here.",
  },
  questions: { title: "No questions waiting", body: "When a familiar asks you something, it shows up here with the answer it recommends." },
  approvals: { title: "No approvals waiting", body: "When a familiar needs your OK, it waits here. Anything unanswered for 2 minutes counts as Deny." },
  drafts: { title: "No drafts to send", body: "Emails, Slack messages, and posts familiars draft for you wait here until you send or discard them." },
};

let lists = 0;

/** The inbox's filters, groups and answer controls, also shown in Quick Ask. */
export function InboxList(props: InboxProps) {
  const inbox = props.inbox;
  const drafts = inbox.drafts;
  const id = `inbox-${++lists}`;
  const [filter, setFilter] = createSignal<InboxFilter>("all");
  showDraftsInInbox(() => setFilter("drafts"));
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal<Set<string>>(new Set());
  const [leaving, setLeaving] = createSignal<Set<string>>(new Set());
  const [departing, setDeparting] = createSignal<Record<string, { item: InboxItem; index: number }>>({});
  const agentById = (agentId: string) => props.agents.find((a) => a.id === agentId);

  // Merge snapshotted departing items at their original indices so fast backend refreshes never interrupt collapse animations.
  const mergedItems = () => {
    const live = inbox.items();
    const entries = Object.values(departing());
    if (!entries.length) return live;
    const liveIds = new Set(live.map((i) => i.id));
    const missing = entries.filter((e) => !liveIds.has(e.item.id)).sort((a, b) => a.index - b.index);
    if (!missing.length) return live;
    const out = [...live];
    for (const entry of missing) {
      out.splice(Math.min(entry.index, out.length), 0, entry.item);
    }
    return out;
  };

  const counts = () => filterCounts(inbox.items(), drafts.all());
  const groups = () => groupByFamiliar(mergedItems(), drafts.all(), filter());
  const ready = () => inbox.loaded() && drafts.loaded();
  const loadError = () => inbox.error() || drafts.error();
  const retry = () => {
    void inbox.reload();
    void drafts.reload();
  };

  // Snapshot before sending so backend refresh events can't yank or reorder the row before its 180ms collapse finishes.
  const run = async (item: InboxItem, send: () => Promise<void>) => {
    if (busy().has(item.id)) return;
    setError("");
    const snapshotIndex = Math.max(0, mergedItems().findIndex((i) => i.id === item.id));
    setDeparting((d) => ({ ...d, [item.id]: { item, index: snapshotIndex } }));
    setBusy((s) => new Set(s).add(item.id));
    try {
      await send();
      const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (!reduced) {
        setLeaving((s) => new Set(s).add(item.id));
        await new Promise((r) => setTimeout(r, 190));
      }
      inbox.drop(item.id);
    } catch (e) {
      setError(errorText(e));
      void inbox.reload();
    } finally {
      setDeparting((d) => {
        if (!(item.id in d)) return d;
        const next = { ...d };
        delete next[item.id];
        return next;
      });
      setBusy((s) => {
        const next = new Set(s);
        next.delete(item.id);
        return next;
      });
      setLeaving((s) => {
        const next = new Set(s);
        next.delete(item.id);
        return next;
      });
    }
  };
  // Theme CSS can restyle this page, so allowing goes through a confirm card it can't reach (see Shield).
  // Denying is always safe and stays one tap.
  const [confirming, setConfirming] = createSignal<{ item: InboxItem; value: ApprovalDecision; label: string; opener: HTMLElement | null } | null>(null);
  const answer = (item: InboxItem, value: string) => {
    if (!isApproval(item)) return run(item, () => api.answerQuestion(item.id, value));
    if (value !== "deny") {
      const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setConfirming({ item, value: value as ApprovalDecision, label: item.options.find((o) => o.value === value)?.label ?? value, opener });
      return;
    }
    return run(item, () => api.answerApproval(item.id, "deny"));
  };
  const confirm = () => {
    const pending = confirming();
    setConfirming(null);
    if (pending) void run(pending.item, () => api.answerApproval(pending.item.id, pending.value));
  };
  const cancel = () => {
    const opener = confirming()?.opener;
    setConfirming(null);
    requestAnimationFrame(() => opener?.focus());
  };
  const dismiss = (item: InboxItem) => run(item, () => api.dismissQuestion(item.id));

  let root!: HTMLDivElement;
  let panel!: HTMLDivElement;
  const rows = () => [...panel.querySelectorAll<HTMLElement>(".inbox-item")];
  const selectedTab = () => document.getElementById(`${id}-${filter()}`);

  const onTabKey = (e: KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const at = FILTERS.findIndex((f) => f.id === filter());
    const to = ({ ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: FILTERS.length - 1 } as Record<string, number>)[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const next = FILTERS[(to + FILTERS.length) % FILTERS.length].id;
    setFilter(next);
    document.getElementById(`${id}-${next}`)?.focus();
  };

  // Up and down (or j and k) move between rows; Tab moves through a row's controls.
  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    const target = e.target as HTMLElement;
    if (target.closest("input, textarea, select")) return;
    const list = rows();
    const row = target.closest<HTMLElement>(".inbox-item");
    const after = list.filter((r) => target.compareDocumentPosition(r) & Node.DOCUMENT_POSITION_FOLLOWING);
    const before = list.filter((r) => r !== row && target.compareDocumentPosition(r) & Node.DOCUMENT_POSITION_PRECEDING);
    let next: HTMLElement | null | undefined;
    if (e.key === "ArrowDown" || e.key === "j") next = after[0];
    else if (e.key === "ArrowUp" || e.key === "k") next = before.length ? before[before.length - 1] : target.getAttribute("role") === "tab" ? null : selectedTab();
    else if (row && e.key === "Home") next = list[0];
    else if (row && e.key === "End") next = list[list.length - 1];
    if (!next) return;
    e.preventDefault();
    next.focus();
  };

  // When an answered row leaves the list with focus inside it, focus moves to the row that takes its place.
  onSettled(() => {
    let lastRow: HTMLElement | null = null;
    let lastIndex = 0;
    const track = (e: FocusEvent) => {
      const row = (e.target as HTMLElement).closest<HTMLElement>(".inbox-item");
      if (!row) return;
      lastRow = row;
      lastIndex = rows().indexOf(row);
    };
    const observer = new MutationObserver(() => {
      if (!lastRow || lastRow.isConnected) return;
      lastRow = null;
      if (document.activeElement && document.activeElement !== document.body) return;
      const list = rows();
      (list[Math.min(lastIndex, list.length - 1)] ?? selectedTab())?.focus();
    });
    root.addEventListener("focusin", track);
    observer.observe(panel, { childList: true, subtree: true });
    return () => {
      root.removeEventListener("focusin", track);
      observer.disconnect();
    };
  });

  return (
    <>
      <div class="inbox" ref={root} onKeyDown={onKey}>
        <div class="inbox-filters" role="tablist" aria-label="Filter" onKeyDown={onTabKey}>
          <For each={FILTERS}>
            {(f) => (
              <button
                role="tab"
                id={`${id}-${f.id}`}
                class="inbox-filter"
                aria-selected={filter() === f.id ? "true" : "false"}
                aria-controls={`${id}-panel`}
                tabindex={filter() === f.id ? 0 : -1}
                onClick={() => setFilter(f.id)}
              >
                {f.label}
                <Show when={ready()}>
                  <span class="inbox-filter-count">{counts()[f.id]}</span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <div class="inbox-panel" id={`${id}-panel`} role="tabpanel" aria-labelledby={`${id}-${filter()}`} aria-busy={ready() ? undefined : "true"} ref={panel}>
          <Show when={error()}>
            <p class="error-box" role="alert">
              {error()}
            </p>
          </Show>
          <Show when={ready() && loadError()}>
            <div class="error-box inbox-load-error" role="alert">
              <span>Couldn't load everything that's waiting. {loadError()}</span>
              <button class="ghost small" onClick={retry}>
                Try again
              </button>
            </div>
          </Show>
          <Show when={!ready()}>
            <div class="list inbox-loading" role="status" aria-label="Loading">
              <For each={[0, 1, 2]}>
                {() => (
                  <div class="inbox-skeleton">
                    <span />
                    <span />
                  </div>
                )}
              </For>
            </div>
          </Show>
          <Show when={ready() && groups().length === 0 && !(loadError() && counts().all === 0)}>
            <EmptyState
              title={EMPTY[filter()].title}
              body={EMPTY[filter()].body}
              action={
                <Show when={filter() !== "all" && counts().all > 0}>
                  <button class="ghost small" onClick={() => setFilter("all")}>
                    Show all {counts().all}
                  </button>
                </Show>
              }
            />
          </Show>
          <For each={groups()} keyed={(g) => g.agentId}>
            {(group) => {
              const agent = () => agentById(group().agentId);
              const color = () => agent()?.avatar.color;
              const groupLeaving = () =>
                group().drafts.length === 0 && group().items.length > 0 && group().items.every((i) => leaving().has(i.id));
              return (
                <div class={["inbox-group-slot", { leaving: groupLeaving() }]}>
                  <div class="inbox-group-inner">
                    <section
                      class="inbox-group"
                      aria-label={agent()?.name ?? "A familiar"}
                      style={color() ? { "--agent": color()!, "--agent-ink": inkFor(color()!) } : undefined}
                    >
                      <button class="inbox-familiar" disabled={!agent()} onClick={() => props.onOpenAgent(group().agentId)}>
                        <Show when={agent()}>{(a) => <BotAvatar avatar={a().avatar} size={20} alive={false} />}</Show>
                        <span>{agent()?.name ?? "A familiar"}</span>
                      </button>
                      <div class="list">
                        <For each={group().items} keyed={(i) => i.id}>
                          {(item) => (
                            <InboxRow
                              item={item()}
                              resolving={busy().has(item().id)}
                              leaving={leaving().has(item().id)}
                              onAnswer={(v) => void answer(item(), v)}
                              onDismiss={() => void dismiss(item())}
                            />
                          )}
                        </For>
                        <For each={group().drafts} keyed={(d) => d.id}>
                          {(draft) => (
                            <div class="inbox-item" tabindex="-1" role="group" aria-label={draftTitle(draft().channel, draft().to)}>
                              <DraftCard draft={draft()} agent={agent()} inline />
                            </div>
                          )}
                        </For>
                      </div>
                    </section>
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </div>
      <Show when={confirming()}>
        {(pending) => (
          <Shield place="center">
            <div class="approvals">
              <div
                class="approval"
                role="alertdialog"
                aria-label={`${pending().label}: ${pending().item.title}`}
                onKeyDown={(e) => {
                  if (e.key !== "Escape") return;
                  e.preventDefault();
                  cancel();
                }}
              >
                <div class="approval-head">
                  <div>
                    <p class="approval-title">
                      {pending().label}: {pending().item.title}
                    </p>
                    <Show when={pending().item.kind === "command"} fallback={<p class="approval-detail">{pending().item.detail}</p>}>
                      <pre class="approval-command">{pending().item.detail}</pre>
                    </Show>
                  </div>
                </div>
                <div class="approval-actions">
                  <button class="ghost small" ref={(el) => requestAnimationFrame(() => el.focus())} onClick={cancel}>
                    Cancel
                  </button>
                  <span class="spacer" />
                  <button class="primary small" onClick={confirm}>
                    {pending().label}
                  </button>
                </div>
              </div>
            </div>
          </Shield>
        )}
      </Show>
    </>
  );
}

function InboxRow(props: { item: InboxItem; resolving?: boolean; leaving?: boolean; onAnswer: (value: string) => void; onDismiss: () => void }) {
  const [own, setOwn] = createSignal("");
  const approval = () => isApproval(props.item);
  const sendOwn = (e: SubmitEvent) => {
    e.preventDefault();
    if (own().trim() && !props.resolving) props.onAnswer(own().trim());
  };
  return (
    <div class={["inbox-slot", { leaving: !!props.leaving }]}>
      <div class="inbox-slot-inner">
        <div class={["inbox-item", { "is-approval": approval(), resolving: !!props.resolving }]} tabindex="-1" role="group" aria-label={props.item.title}>
          <div class="inbox-text">
            <p class="inbox-title">{props.item.title}</p>
            <Show when={props.item.detail}>
              <Show when={props.item.kind === "command"} fallback={<p class="inbox-detail">{props.item.detail}</p>}>
                <pre class="inbox-command">{props.item.detail}</pre>
              </Show>
            </Show>
            <p class="inbox-meta">
              <Show when={approval()} fallback={<>Question · asked {relativeTime(props.item.createdAt ?? Date.now())}</>}>
                <span class="inbox-kind">Needs your OK</span> · {props.item.kind === "secret" ? "type it into the card in the corner within 10 minutes" : "counts as Deny after 2 minutes"}
              </Show>
            </p>
          </div>
          <div class="inbox-options" role="group" aria-label="Answers">
            <For each={optionsInOrder(props.item)}>
              {(option) => {
                const recommended = () => option.value === props.item.recommended;
                const tone = () =>
                  approval()
                    ? recommended()
                      ? option.value === "deny"
                        ? "danger-primary small inbox-recommended"
                        : "primary small inbox-recommended"
                      : option.value === "deny"
                        ? "ghost danger small"
                        : "ghost small"
                    : recommended()
                      ? "ghost small inbox-recommended inbox-recommended-choice"
                      : "ghost small";
                return (
                  <button class={tone()} disabled={!!props.resolving} onClick={() => props.onAnswer(option.value)}>
                    {option.label}
                    <Show when={recommended()}>
                      <span class="inbox-pick">Recommended</span>
                    </Show>
                  </button>
                );
              }}
            </For>
          </div>
          <Show when={!approval()}>
            <form class="inbox-own" onSubmit={sendOwn}>
              <input
                aria-label="Answer in your own words"
                placeholder="Or answer in your own words"
                maxlength={2000}
                disabled={!!props.resolving}
                value={own()}
                onInput={(e) => setOwn(e.currentTarget.value)}
              />
              <button type="submit" class="ghost small" disabled={!!props.resolving || !own().trim()}>
                Send
              </button>
              <button type="button" class="ghost small" disabled={!!props.resolving} onClick={props.onDismiss}>
                Dismiss
              </button>
            </form>
          </Show>
        </div>
      </div>
    </div>
  );
}
