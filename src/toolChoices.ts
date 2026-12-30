import { createEffect, createMemo, createSignal } from "solid-js";
import { api, errorText, type MacApp } from "./api";
import type { FamiliarSource, MailboxAccount } from "./mailbox";

export interface ToolOptions {
  macApps: MacApp[];
  sources: FamiliarSource[];
  connectors: { id: string; name: string; signedIn: boolean; on: boolean }[];
  skills: { name: string; description?: string; on: boolean }[];
}

export interface ToolChanges {
  macApps: Record<string, boolean>;
  sources: Record<string, { account: MailboxAccount; on: boolean }>;
  connectors: Record<string, boolean>;
  skills: Record<string, boolean>;
}

function flipped<T extends { on: boolean }>(before: T[], after: T[], key: (item: T) => string) {
  const saved = new Map(before.map((item) => [key(item), item.on]));
  return Object.fromEntries(after.filter((item) => saved.get(key(item)) !== item.on).map((item) => [key(item), item.on]));
}

// Only send switches the person flipped. The home Mac checks the account they saw before saving.
export function toolChanges(before: ToolOptions, after: ToolOptions): ToolChanges | undefined {
  const sources: ToolChanges["sources"] = {};
  for (const { source, account, on } of before.sources) {
    const edited = after.sources.find((s) => s.source === source);
    if (account && edited && edited.on !== on) sources[source] = { account, on: edited.on };
  }
  const changes = {
    macApps: flipped(before.macApps, after.macApps, (app) => app.id),
    connectors: flipped(before.connectors, after.connectors, (c) => c.id),
    skills: flipped(before.skills, after.skills, (s) => s.name),
    sources,
  };
  return Object.values(changes).some((group) => Object.keys(group).length) ? changes : undefined;
}

type Loaded =
  | { peer: string; initial: ToolOptions; edited: ToolOptions }
  | { peer: string; unsupported: true }
  | { peer: string; error: string };

export function createLinkedTools(peerId: () => string, agentId: string | null = null, isOnline = () => true) {
  const peer = createMemo(peerId);
  const online = createMemo(isOnline);
  const [attempt, setAttempt] = createSignal(0);
  const [loaded, setLoaded] = createSignal<Loaded>();
  createEffect(() => [peer(), online(), attempt()] as const, ([id, connected]) => {
    const current = loaded();
    if (current?.peer === id && "edited" in current && toolChanges(current.initial, current.edited)) return;
    setLoaded(undefined);
    if (!id || !connected) return;
    let live = true;
    api.linkFamiliarTools(id, agentId).then(
      (tools) => {
        if (live) setLoaded(tools ? { peer: id, initial: tools, edited: tools } : { peer: id, unsupported: true });
      },
      (err) => {
        if (live) setLoaded({ peer: id, error: errorText(err) });
      },
    );
    return () => { live = false; };
  });

  // Never render or submit the previous Mac's draft while the new request starts.
  const state = () => loaded()?.peer === peer() ? loaded() : undefined;
  const draft = () => {
    const current = state();
    return current && "edited" in current ? current : undefined;
  };
  return {
    state,
    value: () => draft()?.edited,
    edit: (edited: ToolOptions) => {
      const current = draft();
      if (current) setLoaded({ ...current, edited });
    },
    changes: () => {
      const current = draft();
      return current && toolChanges(current.initial, current.edited);
    },
    blocked: () => {
      const current = state();
      return !!peer() && (!current || "error" in current);
    },
    reload: () => {
      setLoaded(undefined);
      setAttempt((n) => n + 1);
    },
  };
}
