import { createMemo, createSignal, For, Show } from "solid-js";
import { isApproval } from "../inboxList";
import { useMac, errorText, type Familiar, type InboxItem } from "./api";
import { FamiliarFace } from "./Face";
import { phoneOptions, sortInbox, timeAgo } from "./logic";
import { haptic } from "./native";

export function InboxList(props: {
  items: InboxItem[];
  familiars: Familiar[];
  loaded?: boolean;
  offline?: boolean;
  retrying?: boolean;
  retryError?: string;
  onRetry?: () => void;
  setItems: (fn: (items: InboxItem[]) => InboxItem[]) => void;
  reload: () => Promise<void>;
  answers: Record<string, string>;
  onAnswerChange: (itemId: string, value: string) => void;
  focusAgentId?: string | null;
  onReturnToChat?: () => void;
}) {
  const api = useMac();
  const [error, setError] = createSignal("");
  const [busyIds, setBusyIds] = createSignal<Set<string>>(new Set());
  const [leavingIds, setLeavingIds] = createSignal<Set<string>>(new Set());
  const [departing, setDeparting] = createSignal<Record<string, { item: InboxItem; index: number }>>({});
  const [refreshing, setRefreshing] = createSignal(false);
  const [pullY, setPullY] = createSignal(0);
  const familiar = (id: string) => props.familiars.find((f) => f.id === id);
  const focusFamiliar = () => (props.focusAgentId ? familiar(props.focusAgentId) : undefined);

  const sortItems = (list: InboxItem[]) => {
    const base = sortInbox(list);
    const focus = props.focusAgentId;
    if (!focus) return base;
    return [...base].sort(
      (a, b) =>
        Number(isApproval(b)) - Number(isApproval(a)) ||
        Number(b.agentId === focus) - Number(a.agentId === focus) ||
        (a.createdAt ?? 0) - (b.createdAt ?? 0),
    );
  };

  // Merge departing snapshots at their original ordered indices so faster refresh events never yank or reorder a card mid-collapse.
  const ordered = createMemo(() => {
    const live = sortItems(props.items);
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
  });

  // Snapshot before sending and track pending IDs per item so concurrent decisions and refreshes never interrupt collapse.
  const run = async (item: InboxItem, kind: "success" | "warning", send: () => Promise<unknown>) => {
    if (busyIds().has(item.id)) return;
    setError("");
    const snapshotIndex = Math.max(0, ordered().findIndex((i) => i.id === item.id));
    setDeparting((d) => ({ ...d, [item.id]: { item, index: snapshotIndex } }));
    setBusyIds((s) => new Set(s).add(item.id));
    try {
      await send();
      haptic(kind);
      const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (!reduced) {
        setLeavingIds((s) => new Set(s).add(item.id));
        await new Promise((r) => setTimeout(r, 210));
      }
      props.onAnswerChange(item.id, "");
      props.setItems((list) => list.filter((i) => i.id !== item.id));
    } catch (e) {
      haptic("error");
      setError(errorText(e));
    } finally {
      setDeparting((d) => {
        if (!(item.id in d)) return d;
        const next = { ...d };
        delete next[item.id];
        return next;
      });
      setBusyIds((s) => {
        const next = new Set(s);
        next.delete(item.id);
        return next;
      });
      setLeavingIds((s) => {
        const next = new Set(s);
        next.delete(item.id);
        return next;
      });
    }
  };

  let pullStart: number | null = null;
  const onTouchStart = (e: TouchEvent) => {
    const main = (e.currentTarget as HTMLElement).closest(".phone-main");
    if (main && main.scrollTop <= 0 && !refreshing()) pullStart = e.touches[0].clientY;
    else pullStart = null;
  };
  const onTouchMove = (e: TouchEvent) => {
    if (pullStart === null) return;
    const dy = e.touches[0].clientY - pullStart;
    if (dy > 8) setPullY(Math.min(72, dy * 0.45));
    else setPullY(0);
  };
  const onTouchCancel = () => {
    pullStart = null;
    setPullY(0);
  };
  const onTouchEnd = () => {
    const pulled = pullY();
    pullStart = null;
    setPullY(0);
    if (pulled >= 52 && !refreshing()) {
      haptic("light");
      setRefreshing(true);
      void props.reload().finally(() => setRefreshing(false));
    }
  };

  return (
    <section
      class="page"
      aria-label="Inbox"
      onTouchStart={onTouchStart}
      onTouchMove={onTouchMove}
      onTouchEnd={onTouchEnd}
      onTouchCancel={onTouchCancel}
    >
      <Show when={pullY() > 16 || refreshing()}>
        <div class="pull-indicator" role="status">
          {refreshing() ? "Refreshing…" : pullY() >= 52 ? "Release to refresh" : "Pull to refresh"}
        </div>
      </Show>
      <div class="page-head-row">
        <h1 class="page-title">Inbox</h1>
        <Show when={props.onReturnToChat ? focusFamiliar() : undefined}>
          {(agent) => (
            <button type="button" class="return-chip" onClick={props.onReturnToChat}>
              ‹ Back to {agent().name}
            </button>
          )}
        </Show>
      </div>
      <Show when={error()}>
        <p class="error-box" role="alert">
          {error()}
        </p>
      </Show>
      <Show when={ordered().length === 0}>
        <Show
          when={props.loaded !== false}
          fallback={
            <Show
              when={props.offline}
              fallback={<p class="hint" role="status">Checking your Mac…</p>}
            >
              <div class="card brief-offline" role="status">
                <p class="card-detail">Decisions load when your Mac is back.</p>
                <Show when={props.retryError}>
                  <p class="error-box" role="alert">{props.retryError}</p>
                </Show>
                <button type="button" class="ghost" disabled={props.retrying} onClick={() => props.onRetry?.()}>
                  {props.retrying ? "Retrying…" : "Try again"}
                </button>
              </div>
            </Show>
          }
        >
          <div class="empty">
            <p class="empty-title">Nothing to decide</p>
            <p>When a familiar asks you something or needs your OK, it shows up here.</p>
            <Show when={props.onReturnToChat ? focusFamiliar() : undefined}>
              {(agent) => (
                <button type="button" class="primary empty-cta" onClick={props.onReturnToChat}>
                  Return to {agent().name}
                </button>
              )}
            </Show>
          </div>
        </Show>
      </Show>
      <div class="cards inbox-cards">
        <For each={ordered()} keyed={(item) => item.id}>
          {(item) => (
            <div class={["card-slot", { leaving: leavingIds().has(item().id) }]}>
              <div class="card-slot-inner">
                <InboxCard
                  item={item()}
                  familiar={familiar(item().agentId)}
                  own={props.answers[item().id] ?? ""}
                  onOwnChange={(val) => props.onAnswerChange(item().id, val)}
                  focused={props.focusAgentId === item().agentId}
                  resolving={busyIds().has(item().id)}
                  onAnswer={(answer) => void run(item(), answer === "deny" ? "warning" : "success", () => api.answer(item(), answer))}
                  onDismiss={() => void run(item(), "warning", () => api.dismiss(item()))}
                />
              </div>
            </div>
          )}
        </For>
      </div>
    </section>
  );
}

function InboxCard(props: {
  item: InboxItem;
  familiar?: Familiar;
  own: string;
  onOwnChange: (value: string) => void;
  focused?: boolean;
  resolving: boolean;
  onAnswer: (answer: string) => void;
  onDismiss: () => void;
}) {
  const approval = () => isApproval(props.item);
  const sendOwn = (e: SubmitEvent) => {
    e.preventDefault();
    if (props.own.trim() && !props.resolving) props.onAnswer(props.own.trim());
  };
  return (
    <article
      class={["card", "inbox-card", { urgent: approval(), focused: !!props.focused, resolving: props.resolving }]}
      style={props.familiar ? { "--agent": props.familiar.avatar.color } : undefined}
    >
      <div class="card-who">
        <FamiliarFace familiar={props.familiar} size={24} />
        <span class="card-author">{props.familiar?.name ?? "A familiar"}</span>
        <Show
          when={approval()}
          fallback={<span class="card-when">{props.item.createdAt ? timeAgo(props.item.createdAt) : ""}</span>}
        >
          <span class="card-badge urgent">Needs your OK</span>
        </Show>
      </div>
      <h2 class="card-title">{props.item.title}</h2>
      <Show when={props.item.detail}>
        <Show when={props.item.kind === "command"} fallback={<p class="card-detail">{props.item.detail}</p>}>
          <pre class="command">{props.item.detail}</pre>
        </Show>
      </Show>
      <Show when={approval()}>
        <p class="card-note">
          {props.item.kind === "secret" ? "Type it into Grimoire on your Mac within 10 minutes." : "Counts as Deny after 2 minutes. Always allow stays on your Mac."}
        </p>
      </Show>
      <div
        class={[
          "options",
          {
            "approval-options": approval(),
            "has-recommended": approval() && phoneOptions(props.item).some((o) => o.value === props.item.recommended),
          },
        ]}
        role="group"
        aria-label="Answers"
      >
        <For each={phoneOptions(props.item)} keyed={(o) => o.value}>
          {(option) => {
            const recommended = () => option().value === props.item.recommended;
            const tone = () => {
              if (approval()) {
                if (recommended()) return option().value === "deny" ? "danger-primary" : "primary";
                return option().value === "deny" ? "ghost danger" : "ghost";
              }
              return recommended() ? "option-recommended" : "ghost";
            };
            return (
              <button class={tone()} disabled={props.resolving} onClick={() => props.onAnswer(option().value)}>
                <span>{option().label}</span>
                <Show when={recommended()}>
                  <span class="pick">Recommended</span>
                </Show>
              </button>
            );
          }}
        </For>
      </div>
      <Show when={!approval()}>
        <form class="own" onSubmit={sendOwn}>
          <input
            aria-label="Answer in your own words"
            placeholder="Or answer in your own words"
            maxlength={2000}
            disabled={props.resolving}
            value={props.own}
            onInput={(e) => props.onOwnChange(e.currentTarget.value)}
          />
          <div class="own-actions">
            <button type="button" class="ghost" disabled={props.resolving} onClick={props.onDismiss}>
              Dismiss
            </button>
            <button type="submit" class="ghost" disabled={props.resolving || !props.own.trim()}>
              Send
            </button>
          </div>
        </form>
      </Show>
    </article>
  );
}
