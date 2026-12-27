import { alertMac, type Mac } from "./directory";
import { createEffect, createSignal, createStore, For, onCleanup, onSettled, Show } from "solid-js";
import { companion, MacApi, errorText, Refused, token, Unauthorized, type Profile, type Target, type Draft, type Familiar, type InboxItem, type Message, type Today } from "./api";
import { ChatList, Conversation, type ChatDraft, type FailedSend, type QueuedFailedDraft } from "./Chat";
import { DraftList, type DraftEdit } from "./Drafts";
import { InboxList } from "./Inbox";
import { applyChatEvent, backoff, draftAlert, inboxAlert, insertFailedDraft, mergeHistory, mergeRestoredDraft, pendingDrafts, reconcileDraftSegments, replyAlert, titleText, type PhoneEvent, type RestoredSegment, type RestoreFileMode } from "./logic";
import Pair from "./Pair";
import type { Mode, Routes } from "./pairing";
import TodayPage from "./Today";
import { device, haptic, native, onBack, onNotification, onPairingLink, onSwipe, setCanGoBack, type AlertDestination, type SwipePhase } from "./native";
import { Settings, TabBar, Toast, TopBar, type Connection, type Tab } from "./Shell";

export default function App() {
  const fallback = { id: "", name: "" };
  const [profiles, setProfiles] = createSignal<Profile[] | null>(native ? null : token() ? [fallback] : []);
  const [macs, setMacs] = createSignal<Mac[]>([]);
  const [selected, select] = createSignal("");
  const [adding, setAdding] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const [notification, setNotification] = createSignal<AlertDestination>();
  // A new object each time, so opening the same link again tries again.
  const [pairingLink, setPairingLink] = createSignal<{ url: string }>();
  onCleanup(onNotification(setNotification));
  onCleanup(onPairingLink(url => setPairingLink({ url })));
  const pairingOpen = () => adding() || !!pairingLink() || profiles()?.length === 0;
  const openAlert = (mac: Mac, target: AlertDestination) => {
    setNotification(undefined);
    select(mac.id);
    mac.showTab(target.tab);
  };
  createEffect(() => {
    const target = notification();
    if (!target || pairingOpen() || problem() || !profiles()?.length) return;
    const mac = alertMac(macs(), profiles() ?? [], target.deviceId);
    return mac && { mac, target };
  }, match => {
    if (match) openAlert(match.mac, match.target);
  });
  const current = () => profiles()?.find(p => p.id === selected()) ?? profiles()?.[0];
  const readState = async (id?: string) => {
    setProblem("");
    try {
      const state = native ? await device<{ paired: boolean; profiles?: Profile[] }>("state") : { paired: !!token() };
      const saved = state.profiles ?? (state.paired ? [fallback] : []);
      setProfiles(saved.map(p => profiles()?.find(old => old.id === p.id) ?? p));
      if (!saved.length) setNotification(undefined);
      select(id ?? saved[0]?.id ?? "");
      setAdding(false);
    } catch (e) {
      setProblem(errorText(e));
    }
  };
  if (native) void readState();
  const register = (mac: Mac) => {
    setMacs(all => [...all, mac]);
    return () => setMacs(all => all.filter(m => m !== mac));
  };
  const cancel = () => {
    setAdding(false);
    setPairingLink(undefined);
  };
  return (
    <>
      <Show when={problem() || profiles() === null}>
        <div class="pair"><div class="pair-card">
          <p class="wordmark">Grimoire</p>
          <p role="status">{problem() || "Opening your companion…"}</p>
          <Show when={problem()}><button class="ghost" onClick={() => void readState()}>Try again</button></Show>
        </div></div>
      </Show>
      <Show when={!problem() && profiles() !== null && pairingOpen()}>
        <Pair onPaired={(id) => { setPairingLink(undefined); void readState(id); }} onCancel={profiles()?.length ? cancel : undefined} link={pairingLink()} />
      </Show>
      <Show when={notification() && !pairingOpen() && !problem() && profiles()?.length}>
        <div class="pair"><div class="pair-card">
          <p class="wordmark">Grimoire</p>
          <Show when={notification()?.deviceId} fallback={<>
            <p>Which Mac sent this alert?</p>
            <For each={macs()}>{mac => <button class="ghost" onClick={() => openAlert(mac, notification()!)}>{mac.name}</button>}</For>
          </>}>
            <p role="status">Waiting for the Mac that sent this alert. It may be offline or no longer paired.</p>
          </Show>
          <button class="ghost" onClick={() => setNotification(undefined)}>Cancel</button>
        </div></div>
      </Show>
      <For each={profiles() ?? []}>{(profile) => (
        <Home profile={profile} macs={macs()} register={register}
          active={!problem() && !pairingOpen() && !notification() && current() === profile}
          select={select} onAdd={() => setAdding(true)}
          onUnpaired={() => {
            setProfiles(all => all?.filter(p => p !== profile) ?? []);
            if (!profiles()?.length) setNotification(undefined);
            // The phone refuses a Mac it still has saved. This one may have just been the link's Mac.
            setPairingLink(link => link && { ...link });
          }} />
      )}</For>
    </>
  );
}

const canNotify = () => "Notification" in window && window.isSecureContext;

function Home(props: {
  profile: Profile;
  macs: Mac[];
  register: (mac: Mac) => () => void;
  active: boolean;
  select: (id: string) => void;
  onAdd: () => void;
  onUnpaired: () => void;
}) {
  const profileId = props.profile.id || undefined;
  const api = companion(profileId, props.onUnpaired);
  onCleanup(api.endSession);
  const [deviceId, setDeviceId] = createSignal<string>();
  const [installId, setInstallId] = createSignal<string>();
  const [targets, setTargets] = createSignal<Target[]>();
  const [routes, setRoutes] = createSignal<Routes>();
  const refreshRoute = async (mode?: Mode) => {
    if (native) setRoutes(await device<Routes>("connection", { mode, profileId }));
  };
  const [mac, setMac] = createSignal(props.profile.name);
  // Older Macs have the same app version but only serve the original web companion routes.
  const [mobile, setMobile] = createSignal<boolean>();
  const [quietCalls, setQuietCalls] = createSignal(false);
  const [pickModels, setPickModels] = createSignal(false);
  const [connection, setConnection] = createSignal<Connection>("connecting");
  const [tab, setTab] = createSignal<Tab>(native ? "chat" : "inbox");
  const [revision, setRevision] = createSignal(0);
  const [inbox, setInbox] = createSignal<InboxItem[]>([]);
  const [drafts, setDrafts] = createSignal<Draft[]>([]);
  const [inboxLoaded, setInboxLoaded] = createSignal(false);
  const [draftsLoaded, setDraftsLoaded] = createSignal(false);
  const [familiarsLoaded, setFamiliarsLoaded] = createSignal(false);
  const [todaySnapshot, setTodaySnapshot] = createSignal<Today | null>(null);
  const [familiars, setFamiliars] = createSignal<Familiar[]>([]);
  const [busy, setBusy] = createSignal<string[]>([]);
  const [historyError, setHistoryError] = createSignal("");
  const [historyLoaded, setHistoryLoaded] = createSignal(false);
  const [openId, setOpenId] = createSignal<string | null>(null);
  const [chatGeneration, setChatGeneration] = createSignal(0);
  const [animateChatEnter, setAnimateChatEnter] = createSignal(true);
  const [messages, setMessages] = createSignal<Message[]>([]);
  const [toast, setToast] = createSignal<{ text: string; tab: Tab; agentId?: string } | null>(null);
  const [settings, setSettings] = createSignal(false);
  const [notify, setNotify] = createSignal(canNotify() ? Notification.permission : "denied");
  const [draftEdits, setDraftEdits] = createStore<Record<string, DraftEdit>>({});
  const [inboxAnswers, setInboxAnswers] = createStore<Record<string, string>>({});
  const [chatDrafts, setChatDrafts] = createSignal<Record<string, ChatDraft>>({});
  const [failedSends, setFailedSends] = createSignal<Record<string, FailedSend>>({});
  const [reviewReturn, setReviewReturn] = createSignal<string | null>(null);
  const [swipeProgress, setSwipeProgress] = createSignal(0);
  const [swipePhase, setSwipePhase] = createSignal<"idle" | "dragging" | "committing" | "cancelling">("idle");
  const [topbarHeight, setTopbarHeight] = createSignal<number | null>(null);
  const [tabbarHeight, setTabbarHeight] = createSignal<number | null>(null);
  const [chatListOffset, setChatListOffset] = createSignal(0);
  // Why the connection is offline: the Mac answers, but says this phone isn't paired.
  const [refused, setRefused] = createSignal(false);
  const goOffline = (e: unknown) => {
    setConnection("offline");
    setRefused(e instanceof Refused);
  };
  const [retryingOffline, setRetryingOffline] = createSignal(false);
  const [retryError, setRetryError] = createSignal("");
  const [pendingReplace, setPendingReplace] = createSignal<Record<string, boolean>>({});
  const chatScrolls = new Map<string, number>();
  const tabScrolls = new Map<Tab, number>();
  const chatEpochs = new Map<string, number>();
  const knownChatIds = new Map<string, string | null>();
  const recoveredDraftOrigins = new Map<string, string>();
  const draftSegments = new Map<string, RestoredSegment[]>();
  const liveMessageIds = new Set<number>();
  const seenChatIds = new Set<number>();
  let nextSendSeq = 0;
  const claimSendSeq = () => ++nextSendSeq;
  let resetEpoch = 0;
  let wakePoller: () => void = () => {};
  let inFlightSync: Promise<void> | null = null;
  let inFlightSyncMode: "merge" | "replace" | "reset" = "merge";
  let recoverySeq = 0;
  let dismissSettings: (() => void) | undefined;
  let swipeTimer: number | undefined;
  let underlayEl: HTMLDivElement | undefined;
  let mainEl: HTMLElement | undefined;
  let lastChatId: string | null = null;

  const needsReplaceFor = (id: string | null) => !!(id && pendingReplace()[id]);
  const markNeedsReplace = (id: string) =>
    setPendingReplace((all) => (all[id] ? all : { ...all, [id]: true }));
  const clearNeedsReplace = (id: string) =>
    setPendingReplace((all) => {
      if (!all[id]) return all;
      const next = { ...all };
      delete next[id];
      return next;
    });
  const emptyChatDraft: ChatDraft = { text: "", file: null, resized: false };
  const draftFor = (id: string): ChatDraft => chatDrafts()[id] ?? emptyChatDraft;
  const clearErrorOnlyFailedSend = (id: string) =>
    setFailedSends((all) => {
      const existing = all[id];
      if (!existing || existing.drafts.length > 0) return all;
      const next = { ...all };
      delete next[id];
      return next;
    });
  const updateChatDraft = (id: string, patch: Partial<ChatDraft>, opts?: { originEpoch?: string; segments?: RestoredSegment[] }) => {
    if (opts?.originEpoch) recoveredDraftOrigins.set(id, opts.originEpoch);
    else {
      recoveredDraftOrigins.delete(id);
      if (patch.text !== undefined || patch.file !== undefined) clearErrorOnlyFailedSend(id);
    }
    if (opts?.segments !== undefined) {
      if (opts.segments.length > 0) draftSegments.set(id, opts.segments);
      else draftSegments.delete(id);
    } else if (patch.text !== undefined) {
      const reconciled = reconcileDraftSegments(patch.text, draftSegments.get(id) ?? []);
      if (reconciled.length > 0) draftSegments.set(id, reconciled);
      else draftSegments.delete(id);
    }
    setChatDrafts((all) => ({ ...all, [id]: { ...(all[id] ?? emptyChatDraft), ...patch } }));
  };
  const epochOf = (id: string) => `${resetEpoch}:${chatEpochs.get(id) ?? 0}`;
  const clearFailedSend = (id: string) =>
    setFailedSends((all) => {
      if (!(id in all)) return all;
      const next = { ...all };
      delete next[id];
      return next;
    });
  const dismissHeadFailedSend = (id: string) =>
    setFailedSends((all) => {
      const existing = all[id];
      if (!existing) return all;
      const rest = existing.drafts.slice(1);
      if (rest.length === 0) {
        const next = { ...all };
        delete next[id];
        return next;
      }
      return { ...all, [id]: { drafts: rest, error: existing.error } };
    });
  const keepHeadFileOnly = (id: string) =>
    setFailedSends((all) => {
      const existing = all[id];
      const head = existing?.drafts[0];
      if (!existing || !head || !head.file) return all;
      const nextHead: QueuedFailedDraft = { text: "", file: head.file, resized: head.resized, seq: head.seq };
      return { ...all, [id]: { drafts: [nextHead, ...existing.drafts.slice(1)], error: existing.error } };
    });
  const sweepRecoveredDraft = (id: string, validEpoch?: string) => {
    const origin = recoveredDraftOrigins.get(id);
    if (!origin || origin === validEpoch) return;
    recoveredDraftOrigins.delete(id);
    draftSegments.delete(id);
    setChatDrafts((all) => ({ ...all, [id]: emptyChatDraft }));
  };
  const bumpChatEpoch = (id: string) => {
    chatEpochs.set(id, (chatEpochs.get(id) ?? 0) + 1);
    draftSegments.delete(id);
    clearFailedSend(id);
    sweepRecoveredDraft(id, epochOf(id));
  };
  const bumpAllChatEpochs = () => {
    resetEpoch++;
    historyRequest++;
    knownChatIds.clear();
    draftSegments.clear();
    setFailedSends({});
    const currentOpen = openId();
    if (currentOpen) markNeedsReplace(currentOpen);
    for (const id of [...recoveredDraftOrigins.keys()]) {
      sweepRecoveredDraft(id, epochOf(id));
    }
  };
  const recordFailedSend = (id: string, expectedEpoch: string, submitted: QueuedFailedDraft, errMsg: string) => {
    // Only recover failed sends for the same active conversation; never leak into a replaced or deleted chat.
    if (epochOf(id) !== expectedEpoch || !familiars().some((f) => f.id === id)) return;
    const current = draftFor(id);
    if (!current.text && !current.file) {
      const { text, file, resized, seq } = submitted;
      const trimmed = text.trim();
      updateChatDraft(
        id,
        { text, file, resized },
        { originEpoch: expectedEpoch, segments: trimmed ? [{ seq, text: trimmed }] : [] },
      );
      setFailedSends((all) => {
        const prev = all[id];
        // Preserve any earlier unrestored drafts waiting in the queue alongside the auto-restored composer draft.
        return { ...all, [id]: { drafts: prev?.drafts ?? [], error: errMsg } };
      });
    } else {
      // Order queued failures by pre-POST submission seq so out-of-order network failures recover chronologically.
      setFailedSends((all) => {
        const prev = all[id];
        return { ...all, [id]: { drafts: insertFailedDraft(prev?.drafts ?? [], submitted), error: errMsg } };
      });
    }
    if (openId() !== id || tab() !== "chat" || swipePhase() === "committing") {
      alert(`Couldn't send to ${nameOf(id)}.`, "chat", id);
    }
  };

  // Plain variables, read and written synchronously inside the event loop.
  let seenInbox: Set<string> | null = null;
  let seenDrafts: Set<string> | null = null;
  let watching: string | null = null;
  let toastTimer: number | undefined;

  const nameOf = (id: string) => familiars().find((f) => f.id === id)?.name ?? "A familiar";

  const alert = (text: string | null, target: Tab, agentId?: string) => {
    if (!text || !props.active) return;
    clearTimeout(toastTimer);
    setToast({ text, tab: target, agentId });
    toastTimer = window.setTimeout(() => setToast(null), 5000);
    if (!native && document.hidden && canNotify() && Notification.permission === "granted") {
      try {
        new Notification("Grimoire", { body: text, tag: target });
      } catch {
        // Some mobile browsers only allow notifications from a service worker. The banner still shows.
      }
    }
  };

  let helloRequest = 0;
  let inboxRequest = 0;
  let draftsRequest = 0;
  let familiarsRequest = 0;
  const loadHello = async () => {
    const req = ++helloRequest;
    const h = await api.hello();
    if (req !== helloRequest) return;
    setMac(h.mac);
    setDeviceId(h.deviceId);
    setMobile((h.companionVersion ?? 1) >= 2);
    setQuietCalls((h.companionVersion ?? 1) >= 3);
    setPickModels((h.companionVersion ?? 1) >= 4);
  };
  const loadInbox = async () => {
    const req = ++inboxRequest;
    const list = await api.inbox();
    if (req !== inboxRequest) return;
    alert(inboxAlert(seenInbox, list, nameOf), "inbox");
    seenInbox = new Set([...(seenInbox ?? []), ...list.map((i) => i.id)]);
    setInbox(list);
    setInboxLoaded(true);
  };
  const loadDrafts = async () => {
    const req = ++draftsRequest;
    const list = await api.drafts();
    if (req !== draftsRequest) return;
    alert(draftAlert(seenDrafts, list, nameOf), "drafts");
    seenDrafts = new Set([...(seenDrafts ?? []), ...list.map((d) => d.id)]);
    setDrafts(list);
    setDraftsLoaded(true);
  };
  const loadFamiliars = async (fromSync = false) => {
    const req = ++familiarsRequest;
    const { familiars: list, busy: running, summon, installId } = await api.familiars();
    if (req !== familiarsRequest) return;
    const currentOpen = openId();
    const removedName = currentOpen ? familiars().find((f) => f.id === currentOpen)?.name : undefined;
    const liveIds = new Set(list.map((f) => f.id));
    for (const oldId of [...knownChatIds.keys()]) {
      if (!liveIds.has(oldId)) {
        knownChatIds.delete(oldId);
        clearNeedsReplace(oldId);
        bumpChatEpoch(oldId);
      }
    }
    let switchedOpen = false;
    for (const f of list) {
      if (f.chatId === undefined) continue;
      const prevChatId = knownChatIds.get(f.id);
      if (prevChatId !== undefined && prevChatId !== null && prevChatId !== f.chatId) {
        bumpChatEpoch(f.id);
        markNeedsReplace(f.id);
        if (f.id === currentOpen) {
          switchedOpen = true;
          // Invalidate any in-flight history GET for the previous chat so a delayed response can never land.
          historyRequest++;
          liveMessageIds.clear();
          seenChatIds.clear();
          setHistoryLoaded(false);
          setHistoryError("");
          setAnimateChatEnter(false);
          setChatGeneration((value) => value + 1);
          setMessages([]);
        }
      }
      knownChatIds.set(f.id, f.chatId);
    }
    setInstallId(installId);
    setTargets(summon);
    setFamiliars(list);
    setBusy(running);
    setFamiliarsLoaded(true);
    if (currentOpen && !liveIds.has(currentOpen)) {
      historyRequest++;
      bumpChatEpoch(currentOpen);
      clearNeedsReplace(currentOpen);
      setOpenId(null);
      liveMessageIds.clear();
      seenChatIds.clear();
      setHistoryLoaded(false);
      setHistoryError("");
      setMessages([]);
      if (removedName) alert(`${removedName} was removed on your Mac.`, "chat");
    } else if (switchedOpen && !fromSync) {
      void retrying(() => loadMessages("replace"));
    }
  };
  // Only the latest history request for the current chat epoch lands, so a slow older one can't replace a newer transcript.
  let historyRequest = 0;
  const loadHistory = async (id: string, merge: boolean, invalidateChat = !merge) => {
    const request = ++historyRequest;
    // Keep replacement semantics sticky per familiar until a fresh transcript for this epoch actually loads,
    // so a failed 503 or Back/reopen never lets Reload chat mix stale bubbles or unlocks Send early.
    if (!merge) {
      markNeedsReplace(id);
      if (openId() === id) liveMessageIds.clear();
    }
    if (!merge && invalidateChat && openId() === id) {
      bumpChatEpoch(id);
      seenChatIds.clear();
      setHistoryLoaded(false);
      setAnimateChatEnter(false);
      setChatGeneration((value) => value + 1);
      setMessages([]);
    }
    const startEpoch = epochOf(id);
    let list: Message[];
    try {
      list = await api.messages(id);
    } catch (e) {
      if (request === historyRequest && openId() === id && epochOf(id) === startEpoch) {
        setHistoryError(errorText(e));
      }
      throw e;
    }
    if (request !== historyRequest || openId() !== id || epochOf(id) !== startEpoch) return;
    setHistoryError("");
    if (!merge) {
      clearNeedsReplace(id);
      seenChatIds.clear();
      for (const item of list) seenChatIds.add(item.id);
      // Merge only live events that arrived *during* this replacement fetch; never retain stale pre-replace bubbles.
      setMessages((live) => mergeHistory(list, live.filter((m) => liveMessageIds.has(m.id))));
    } else {
      for (const item of list) seenChatIds.add(item.id);
      setMessages((live) => mergeHistory(list, live));
    }
    setHistoryLoaded(true);
  };
  const loadMessages = async (mode: "merge" | "replace" | "reset" = "merge") => {
    const id = openId();
    if (!id) return;
    if (mode === "reset") await loadHistory(id, false, true);
    else if (mode === "replace" || needsReplaceFor(id)) await loadHistory(id, false, false);
    else await loadHistory(id, true, false);
  };

  // Deduplicate concurrent recovery refreshes. Only core endpoints decide Mac reachability;
  // transcript mode ("merge" | "replace" | "reset") is kept separate from draft invalidation.
  const syncAll = (historyMode: "merge" | "replace" | "reset" = "merge") => {
    const rank = { merge: 0, replace: 1, reset: 2 };
    if (inFlightSync) {
      if (rank[historyMode] > rank[inFlightSyncMode]) {
        return inFlightSync.then(() => loadMessages(historyMode).catch(() => {}));
      }
      return inFlightSync;
    }
    inFlightSyncMode = historyMode;
    inFlightSync = (async () => {
      const familiarsPromise = loadFamiliars(true);
      const historyPromise = familiarsPromise.then(
        () => loadMessages(historyMode).catch(() => {}),
        () => {},
      );
      const coreResults = await Promise.allSettled([loadHello(), familiarsPromise, loadInbox(), loadDrafts()]);
      await historyPromise;
      const failed = coreResults.find((r): r is PromiseRejectedResult => r.status === "rejected");
      if (failed) throw failed.reason;
    })().finally(() => {
      inFlightSync = null;
      inFlightSyncMode = "merge";
    });
    return inFlightSync;
  };

  const retryConnection = async () => {
    if (retryingOffline()) return;
    const attempt = ++recoverySeq;
    setRetryingOffline(true);
    setRetryError("");
    try {
      // Refresh the transcript without merging stale history, while preserving recovered drafts
      // unless the returned transcript proves the familiar switched chats while offline.
      await syncAll("replace");
      setConnection("online");
      setRetryError("");
      setRevision((n) => n + 1);
      wakePoller();
    } catch (e) {
      if (!(e instanceof Unauthorized)) {
        if (attempt === recoverySeq) goOffline(e);
        if (attempt === recoverySeq || connection() !== "online") setRetryError(errorText(e));
      }
    } finally {
      setRetryingOffline(false);
    }
  };

  // An event says a list changed; a failed reload tries again, then waits for the next good poll,
  // so the change isn't lost.
  const stale = new Set<() => Promise<void>>();
  const retrying = async (load: () => Promise<void>) => {
    stale.delete(load);
    for (let attempt = 0; attempt < 4; attempt++) {
      try {
        return await load();
      } catch (e) {
        if (e instanceof Unauthorized) return;
        await new Promise((r) => setTimeout(r, backoff(attempt)));
      }
    }
    stale.add(load);
  };

  const apply = (event: PhoneEvent) => {
    if (event.kind === "message" || event.kind === "delta") {
      const id = openId();
      if (event.kind === "message" && id && event.payload.agentId === id) {
        if (!seenChatIds.has(event.payload.id)) {
          seenChatIds.add(event.payload.id);
          liveMessageIds.add(event.payload.id);
        }
      }
      if (id) setMessages((list) => applyChatEvent(list, id, event));
      if (event.kind === "message") {
        const m = event.payload;
        if (m.role === "user" || (m.role === "assistant" && m.status !== "streaming")) {
          setFamiliars((items) => items.map((f) => f.id === m.agentId && m.createdAt >= (f.recent?.createdAt ?? 0)
            ? { ...f, recent: { role: m.role, status: m.status, text: m.text.slice(0, 140), createdAt: m.createdAt } } : f));
        }
      }
    } else if (event.kind === "status") {
      const { agentId, busy: running } = event.payload;
      setBusy((list) => (running ? [...new Set([...list, agentId])] : list.filter((id) => id !== agentId)));
      alert(replyAlert(event, watching, nameOf), "chat", agentId);
    } else if (event.kind === "chat") {
      knownChatIds.delete(event.payload.agentId);
      void retrying(() => loadFamiliars(false));
      bumpChatEpoch(event.payload.agentId);
      markNeedsReplace(event.payload.agentId);
      // The familiar switched chats on the Mac, so the open one shows its new chat.
      if (event.payload.agentId === openId()) {
        historyRequest++;
        liveMessageIds.clear();
        seenChatIds.clear();
        setHistoryLoaded(false);
        setHistoryError("");
        setAnimateChatEnter(false);
        setChatGeneration((value) => value + 1);
        setMessages([]);
        void retrying(() => loadMessages("replace"));
      }
    } else if (event.kind === "today") setRevision((n) => n + 1);
    else if (event.kind === "inbox") void retrying(loadInbox);
    else if (event.kind === "drafts") void retrying(loadDrafts);
    else if (event.kind === "familiars") void retrying(() => loadFamiliars(false));
    else if (event.kind === "linked") {
      void retrying(() => loadFamiliars(false));
      if (openId()?.startsWith("peer:")) void retrying(() => loadMessages());
    }
  };

  onSettled(() => {
    const stop = new AbortController();
    // A phone that comes back from the background, or back online, retries at once instead of waiting out the backoff.
    let wake = () => {};
    const sleep = (ms: number) =>
      new Promise<void>((r) => {
        const timer = setTimeout(r, ms);
        const wakeup = () => {
          clearTimeout(timer);
          r();
        };
        wake = wakeup;
        wakePoller = wakeup;
      });
    const retry = () => document.visibilityState === "visible" && wake();
    document.addEventListener("visibilitychange", retry);
    window.addEventListener("online", retry);
    void (async () => {
      let seq: number | null = null;
      let epoch: string | null = null;
      let failures = 0;
      while (!stop.signal.aborted) {
        const attempt = ++recoverySeq;
        try {
          const batch = await api.events(seq, stop.signal);
          void refreshRoute().catch(() => {});
          for (const load of [...stale]) void retrying(load);
          if (seq === null || batch.reset || batch.epoch !== epoch) {
            const replaceHistory = batch.reset || (epoch !== null && batch.epoch !== epoch);
            if (replaceHistory) bumpAllChatEpochs();
            await syncAll(replaceHistory ? "reset" : "merge");
            setRevision((n) => n + 1);
          } else batch.events.forEach(apply);
          setConnection("online");
          setRetryError("");
          failures = 0;
          seq = batch.seq;
          epoch = batch.epoch;
        } catch (e) {
          if (stop.signal.aborted || e instanceof Unauthorized) return;
          if (attempt === recoverySeq) goOffline(e);
          await sleep(backoff(failures++));
        }
      }
    })();
    return () => {
      stop.abort();
      wakePoller = () => {};
      document.removeEventListener("visibilitychange", retry);
      window.removeEventListener("online", retry);
      clearTimeout(toastTimer);
      clearTimeout(swipeTimer);
      document.title = titleText(0);
    };
  });

  createEffect(
    () => props.active ? inbox().length : null,
    (n) => {
      if (n !== null) document.title = titleText(n);
    },
  );

  // The chat the person is looking at, so its finished replies don't raise a banner.
  createEffect(
    () => (tab() === "chat" ? openId() : null),
    (id) => {
      watching = id;
    },
  );

  const changeMode = async (mode: Mode) => {
    await refreshRoute(mode);
    setConnection("connecting");
    try {
      await api.hello();
      await refreshRoute();
      setConnection("online");
    } catch (e) {
      goOffline(e);
      throw e;
    }
  };

  const switchTab = (next: Tab, opts?: { resetScroll?: boolean }) => {
    const current = tab();
    if (mainEl && !inConversation()) tabScrolls.set(current, mainEl.scrollTop);
    setTab(next);
    requestAnimationFrame(() => {
      if (mainEl) mainEl.scrollTop = opts?.resetScroll ? 0 : (tabScrolls.get(next) ?? 0);
    });
  };

  const openChat = (id: string | null) => {
    clearTimeout(swipeTimer);
    setReviewReturn(null);
    setSwipePhase("idle");
    setSwipeProgress(0);
    if (id && tab() === "chat" && !inConversation() && mainEl) {
      const y = mainEl.scrollTop;
      tabScrolls.set("chat", y);
      setChatListOffset(y);
    } else if (id) {
      setChatListOffset(tabScrolls.get("chat") ?? 0);
    }
    if (id) lastChatId = id;
    const same = id !== null && id === openId();
    setHistoryError("");
    if (!same) {
      liveMessageIds.clear();
      seenChatIds.clear();
      setHistoryLoaded(false);
      setAnimateChatEnter(true);
      setMessages([]);
    }
    setOpenId(id);
    switchTab("chat");
    if (id && !same) void loadHistory(id, !needsReplaceFor(id), false).catch(() => {});
  };

  const openReviewFor = (agentId: string) => {
    haptic("light");
    setReviewReturn(agentId);
    switchTab("inbox", { resetScroll: true });
  };

  const returnFromReview = () => {
    const target = reviewReturn();
    setReviewReturn(null);
    if (target) {
      setOpenId(target);
      switchTab("chat");
    }
  };

  const selectTab = (next: Tab) => {
    haptic("light");
    if (next !== "inbox") setReviewReturn(null);
    if (next === "chat" && tab() === "chat" && openId()) {
      const closingId = openId() ?? lastChatId;
      setOpenId(null);
      restoreChatList(closingId);
      return;
    }
    switchTab(next);
  };

  const open = () => familiars().find((f) => f.id === openId());
  const inConversation = () => tab() === "chat" && !!open();
  const pendingFor = (agentId: string) => inbox().filter((i) => i.agentId === agentId).length;

  const restoreChatList = (id: string | null) => {
    requestAnimationFrame(() => {
      if (mainEl && tab() === "chat" && !inConversation()) {
        mainEl.scrollTop = tabScrolls.get("chat") ?? 0;
      }
      if (id) {
        document.querySelector<HTMLElement>(`.familiar-row[data-familiar-id="${id}"]`)?.focus({ preventScroll: true });
      }
    });
  };

  // Shared 2-layer animated dismissal for Back button, Android hardware Back, and iOS interactive edge swipe.
  const closeConversation = () => {
    if (!inConversation() || swipePhase() === "committing") return;
    clearTimeout(swipeTimer);
    const closingId = openId() ?? lastChatId;
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setSwipePhase("idle");
      setSwipeProgress(0);
      setOpenId(null);
      restoreChatList(closingId);
      return;
    }
    setSwipePhase("committing");
    requestAnimationFrame(() => {
      setSwipeProgress(1);
    });
    swipeTimer = window.setTimeout(() => {
      setOpenId(null);
      setSwipePhase("idle");
      setSwipeProgress(0);
      restoreChatList(closingId);
    }, 190);
  };

  // Make covered ChatList truly inert so keyboard/screen-reader focus cannot escape into hidden rows.
  createEffect(inConversation, (covered) => {
    if (underlayEl) underlayEl.inert = covered;
  });

  // Keep native shells informed so iOS edge-swipe and Android predictive Back only intercept when there is a back target.
  createEffect(
    () => props.active ? settings() || (tab() === "inbox" && !!reviewReturn()) || inConversation() : null,
    (canBack) => { if (canBack !== null) setCanGoBack(canBack); },
  );

  const back = () => {
    if (settings()) {
      if (dismissSettings) dismissSettings();
      else setSettings(false);
      return true;
    }
    if (tab() === "inbox" && reviewReturn()) {
      returnFromReview();
      return true;
    }
    if (inConversation()) {
      closeConversation();
      return true;
    }
    return false;
  };

  const swipe = (progress: number, phase: SwipePhase) => {
    if (settings()) {
      if (phase === "commit") {
        if (dismissSettings) dismissSettings();
        else setSettings(false);
      }
      return;
    }
    if (tab() === "inbox" && reviewReturn()) {
      if (phase === "commit") returnFromReview();
      return;
    }
    if (!inConversation()) return;
    clearTimeout(swipeTimer);
    if (phase === "move") {
      setSwipePhase("dragging");
      setSwipeProgress(Math.max(0, Math.min(1, progress)));
    } else if (phase === "commit") {
      closeConversation();
    } else {
      setSwipePhase("cancelling");
      requestAnimationFrame(() => setSwipeProgress(0));
      swipeTimer = window.setTimeout(() => {
        setSwipePhase("idle");
      }, 240);
    }
  };

  const unpair = async (localOnly: boolean) => {
    if (localOnly) await device("forget", { profileId });
    else await api.unpair().catch((e) => {
      if (!(e instanceof Unauthorized)) throw e;
    });
    api.endSession();
    props.onUnpaired();
  };

  createEffect(() => props.active, (active) => {
    if (!active) return;
    const offBack = onBack(back);
    const offSwipe = onSwipe(swipe);
    return () => { offBack(); offSwipe(); };
  });

  const openHere = (id: string) => {
    props.select(props.profile.id);
    openChat(id);
  };
  onSettled(() => props.register({
    id: props.profile.id,
    get name() { return mac() || "Your Mac"; },
    get installId() { return installId(); },
    get deviceId() { return deviceId(); },
    showTab(target) {
      setSettings(false);
      openChat(null);
      switchTab(target, { resetScroll: true });
    },
    get online() { return connection() === "online"; },
    get loaded() { return familiarsLoaded(); },
    get familiars() { return familiars(); },
    get targets() { return targets(); },
    get busy() { return busy(); },
    pending: pendingFor,
    open: openHere,
    async summon(input) {
      const made = await api.summon(input);
      // An earlier list request must not remove the new familiar as its chat opens.
      setFamiliars(list => [...list.filter(f => f.id !== made.id), made]);
      void retrying(() => loadFamiliars(false));
      return made.id;
    },
  }));

  const turnOnAlerts = async () => setNotify(await Notification.requestPermission());

  const showChrome = () => !inConversation() || swipePhase() !== "idle";
  const phoneStyle = () => {
    const s: Record<string, string> = { "--swipe-x": String(swipeProgress()) };
    if (topbarHeight() !== null) s["--topbar-h"] = `${topbarHeight()}px`;
    if (tabbarHeight() !== null) s["--tabbar-h"] = `${tabbarHeight()}px`;
    return s;
  };

  return (
    <Show when={props.active}>
    <MacApi value={api}>
    <div
      class={[
        "phone",
        {
          "in-chat": inConversation(),
          "is-swiping": swipePhase() !== "idle",
          "swipe-dragging": swipePhase() === "dragging",
          "swipe-committing": swipePhase() === "committing",
          "swipe-cancelling": swipePhase() === "cancelling",
        },
      ]}
      style={phoneStyle()}
    >
      <Show when={showChrome()}>
        <TopBar
          mac={mac()}
          routes={routes()}
          connection={connection()}
          refused={refused()}
          onSettings={() => {
            void refreshRoute().catch(() => {});
            setSettings(true);
          }}
          onHeight={setTopbarHeight}
        />
      </Show>
      <div class="toast-region" role="status" aria-live="polite" aria-atomic="true">
        <Show when={toast()}>
          {(t) => (
            <Toast
              text={t().text}
              onOpen={() => {
                setToast(null);
                if (t().agentId) openChat(t().agentId!);
                else switchTab(t().tab, { resetScroll: true });
              }}
            />
          )}
        </Show>
      </div>
      <main ref={mainEl} class="phone-main">
        <Show when={tab() === "today"}>
          <TodayPage
            supported={mobile()}
            offline={connection() === "offline"}
            revision={revision()}
            snapshot={todaySnapshot()}
            onSnapshot={setTodaySnapshot}
            inbox={inboxLoaded() ? inbox().length : null}
            drafts={draftsLoaded() ? pendingDrafts(drafts()).length : null}
            running={familiars().filter((f) => busy().includes(f.id))}
            familiars={familiars()}
            retrying={retryingOffline()}
            retryError={retryError()}
            onRetry={() => void retryConnection()}
            onChat={openChat}
            onTab={selectTab}
          />
        </Show>
        <Show when={tab() === "inbox"}>
          <InboxList
            items={inbox()}
            familiars={familiars()}
            loaded={inboxLoaded()}
            offline={connection() === "offline"}
            retrying={retryingOffline()}
            retryError={retryError()}
            onRetry={() => void retryConnection()}
            setItems={setInbox}
            reload={() => loadInbox().catch(() => {})}
            answers={inboxAnswers}
            onAnswerChange={(id, value) => setInboxAnswers((all) => {
              if (value) all[id] = value;
              else delete all[id];
            })}
            focusAgentId={reviewReturn()}
            onReturnToChat={reviewReturn() ? returnFromReview : undefined}
          />
        </Show>
        <Show when={tab() === "drafts"}>
          <DraftList
            drafts={drafts()}
            familiars={familiars()}
            loaded={draftsLoaded()}
            offline={connection() === "offline"}
            retrying={retryingOffline()}
            retryError={retryError()}
            onRetry={() => void retryConnection()}
            edits={draftEdits}
            setEdits={setDraftEdits}
            reload={() => loadDrafts().catch(() => {})}
          />
        </Show>
        <Show when={tab() === "chat"}>
          <div class="chat-stack">
            <div
              ref={underlayEl}
              class={[
                "chat-underlay",
                {
                  covered: inConversation(),
                  dragging: swipePhase() === "dragging",
                  committing: swipePhase() === "committing",
                  cancelling: swipePhase() === "cancelling",
                },
              ]}
              aria-hidden={inConversation() ? "true" : undefined}
              style={inConversation() ? { "--underlay-scroll": `${chatListOffset()}px` } : undefined}
            >
              <ChatList
                macs={props.macs}
                current={props.profile.id}
                offline={connection() === "offline"}
                retrying={retryingOffline()}
                retryError={retryError()}
                onRetry={() => void retryConnection()}
              />
            </div>
            <Show when={open() && openId() + ":" + chatGeneration()} keyed>
              {(_key) => {
                const mountedFamiliar = open()!;
                const mountedId = mountedFamiliar.id;
                const mountedGen = chatGeneration();
                const mountedEpoch = epochOf(mountedId);
                return (
                <div class="conversation-layer">
                  <Conversation
                    familiar={open() ?? mountedFamiliar}
                    canStop={mobile() === true && !(open() ?? mountedFamiliar).home}
                    quietCalls={quietCalls() && !(open() ?? mountedFamiliar).home}
                    canPickModel={pickModels() && !(open() ?? mountedFamiliar).home && (open() ?? mountedFamiliar).provider !== "acp"}
                    onFamiliarChanged={(saved) => setFamiliars((list) => list.map((f) => (f.id === saved.id ? { ...f, model: saved.model } : f)))}
                    active={
                      connection() === "online" &&
                      !settings() &&
                      (open() ?? mountedFamiliar).home?.online !== false &&
                      !needsReplaceFor(mountedId) &&
                      (historyLoaded() || !historyError())
                    }
                    offline={connection() === "offline"}
                    pendingCount={pendingFor(mountedId)}
                    onOpenInbox={() => openReviewFor(mountedId)}
                    historyError={historyError()}
                    historyLoaded={historyLoaded()}
                    animateEnter={animateChatEnter()}
                    liveIds={liveMessageIds}
                    seenIds={seenChatIds}
                    retry={() => void loadMessages(needsReplaceFor(mountedId) ? "replace" : "merge").catch(() => {})}
                    messages={messages()}
                    busy={busy().includes(mountedId)}
                    draft={draftFor(mountedId)}
                    failedSend={failedSends()[mountedId]}
                    onClearFailedSend={() => dismissHeadFailedSend(mountedId)}
                    onRestoreFailedSend={(fileMode?: RestoreFileMode) => {
                      const failed = failedSends()[mountedId];
                      const head = failed?.drafts[0];
                      if (!head || (!head.text && !head.file)) {
                        dismissHeadFailedSend(mountedId);
                        return;
                      }
                      const currentDraft = draftFor(mountedId);
                      const merged = mergeRestoredDraft(currentDraft, head, {
                        fileMode,
                        segments: draftSegments.get(mountedId),
                      });
                      if (!merged.ok) {
                        setFailedSends((all) => {
                          const existing = all[mountedId];
                          return existing ? { ...all, [mountedId]: { ...existing, error: merged.error } } : all;
                        });
                        return;
                      }
                      updateChatDraft(mountedId, merged.draft, { segments: merged.segments });
                      if (fileMode === "text-only" && head.file) {
                        // Keep the failed attachment in the queue so restoring text never silently drops a file.
                        keepHeadFileOnly(mountedId);
                      } else {
                        dismissHeadFailedSend(mountedId);
                      }
                    }}
                    claimSendSeq={claimSendSeq}
                    onSendFailed={(submitted, errMsg) => recordFailedSend(mountedId, mountedEpoch, submitted, errMsg)}
                    onDraftChange={(patch) => updateChatDraft(mountedId, patch)}
                    initialScroll={chatScrolls.get(mountedId)}
                    onScrollChange={(top) => chatScrolls.set(mountedId, top)}
                    swipeProgress={swipeProgress()}
                    swipePhase={swipePhase()}
                    onBack={closeConversation}
                    onSent={(m) => {
                      if (chatGeneration() !== mountedGen) return;
                      clearErrorOnlyFailedSend(mountedId);
                      seenChatIds.add(m.id);
                      setMessages((list) => applyChatEvent(list, openId() ?? "", { kind: "message", payload: m }));
                    }}
                  />
                </div>
                );
              }}
            </Show>
          </div>
        </Show>
      </main>
      <Show when={showChrome()}>
        <TabBar
          tab={tab()}
          inbox={inbox().length}
          drafts={pendingDrafts(drafts()).length}
          onTab={selectTab}
          onHeight={setTabbarHeight}
        />
      </Show>
      <Show when={settings()}>
        <Settings
          macs={props.macs}
          current={props.profile.id}
          onSelect={(id) => { setSettings(false); props.select(id); }}
          onAdd={() => { setSettings(false); props.onAdd(); }}
          routes={routes()}
          changeMode={changeMode}
          supported={mobile()}
          mac={mac()}
          notify={!native && canNotify() ? notify() : null}
          onTurnOnAlerts={() => void turnOnAlerts()}
          offline={connection() === "offline"}
          onUnpair={unpair}
          registerDismiss={(fn) => { dismissSettings = fn; }}
          onClose={() => {
            dismissSettings = undefined;
            setSettings(false);
          }}
        />
      </Show>
    </div>
    </MacApi>
    </Show>
  );
}
