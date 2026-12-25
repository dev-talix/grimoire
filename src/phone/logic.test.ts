import { describe, expect, test } from "bun:test";
import type { Draft, InboxItem } from "../api";
import type { Message } from "./api";
import { callNumber, canSubmit, currentModel, encodeFile, insertFailedDraft, mergeRestoredDraft, messageStatus, plainPreview, recentDragVelocity, reconcileDraftSegments, scaledPhoto, sheetDismissMotion, voiceAnswer, voiceProgress, applyChatEvent, backoff, draftAlert, inboxAlert, mergeHistory, pendingDrafts, phoneOptions, replyAlert, sortInbox, titleText } from "./logic";

const msg = (id: number, text: string, extra: Partial<Message> = {}): Message => ({
  id,
  agentId: "a1",
  role: "assistant",
  text,
  status: "done",
  source: null,
  createdAt: id,
  updatedAt: null,
  ...extra,
});

const item = (id: string, kind: InboxItem["kind"], createdAt: number | null = null): InboxItem => ({
  id,
  kind,
  agentId: "a1",
  title: `Title ${id}`,
  detail: "",
  options:
    kind === "question"
      ? [
          { value: "x", label: "X" },
          { value: "y", label: "Y" },
        ]
      : [
          { value: "once", label: "Allow once" },
          { value: "always", label: "Always allow" },
          { value: "deny", label: "Deny" },
        ],
  recommended: kind === "question" ? "y" : "once",
  createdAt,
});

const draft = (id: string, state: Draft["state"]): Draft => ({
  id,
  agentId: "a1",
  channel: "email",
  to: ["a@example.com"],
  subject: "Hi",
  body: "Hello",
  note: null,
  state,
  createdAt: 1,
  closedAt: null,
});

const nameOf = (id: string) => (id === "a1" ? "Wren" : "Moss");

describe("chat events", () => {
  test("appends streamed chunks to the message they name", () => {
    const start = [msg(1, "hi", { role: "user" }), msg(2, "", { status: "streaming" })];
    const after = applyChatEvent(applyChatEvent(start, "a1", { kind: "delta", payload: { agentId: "a1", messageId: 2, chunk: "Hel" } }), "a1", {
      kind: "delta",
      payload: { agentId: "a1", messageId: 2, chunk: "lo" },
    });
    expect(after.map((m) => m.text)).toEqual(["hi", "Hello"]);
  });

  test("a message event replaces the streamed copy, or adds a new one in id order", () => {
    const start = [msg(1, "a"), msg(3, "partial", { status: "streaming" })];
    const replaced = applyChatEvent(start, "a1", { kind: "message", payload: msg(3, "final") });
    expect(replaced.map((m) => [m.id, m.text, m.status])).toEqual([
      [1, "a", "done"],
      [3, "final", "done"],
    ]);
    const added = applyChatEvent(replaced, "a1", { kind: "message", payload: msg(2, "b") });
    expect(added.map((m) => m.id)).toEqual([1, 2, 3]);
  });

  test("ignores events for another familiar", () => {
    const start = [msg(1, "a")];
    expect(applyChatEvent(start, "a1", { kind: "message", payload: msg(2, "b", { agentId: "a2" }) })).toEqual(start);
    expect(applyChatEvent(start, "a1", { kind: "delta", payload: { agentId: "a2", messageId: 1, chunk: "!" } })).toEqual(start);
  });
});

describe("inbox", () => {
  test("approvals offer only Allow once and Deny", () => {
    expect(phoneOptions(item("p", "command")).map((o) => o.value)).toEqual(["once", "deny"]);
  });

  test("questions keep every option, recommended first", () => {
    expect(phoneOptions(item("q", "question")).map((o) => o.value)).toEqual(["y", "x"]);
  });

  test("approvals come before questions, questions oldest first", () => {
    const sorted = sortInbox([item("q2", "question", 20), item("q1", "question", 10), item("p", "command")]);
    expect(sorted.map((i) => i.id)).toEqual(["p", "q1", "q2"]);
  });

  test("the tab title counts what waits", () => {
    expect(titleText(0)).toBe("Grimoire");
    expect(titleText(3)).toBe("(3) Grimoire");
  });

  test("pending drafts leave out sent and discarded ones", () => {
    expect(pendingDrafts([draft("1", "draft"), draft("2", "sent"), draft("3", "discarded")]).map((d) => d.id)).toEqual(["1"]);
  });
});

describe("alerts", () => {
  test("no banner on the first load", () => {
    expect(inboxAlert(null, [item("q", "question")], nameOf)).toBeNull();
    expect(draftAlert(null, [draft("1", "draft")], nameOf)).toBeNull();
  });

  test("a banner for a new inbox item, approvals named first", () => {
    expect(inboxAlert(new Set(["old"]), [item("old", "question"), item("q", "question")], nameOf)).toBe("Wren asks: Title q");
    expect(inboxAlert(new Set(), [item("q", "question"), item("p", "command")], nameOf)).toBe("Wren needs your OK (and 1 more)");
    expect(inboxAlert(new Set(["q"]), [item("q", "question")], nameOf)).toBeNull();
  });

  test("a banner for a new pending draft only", () => {
    expect(draftAlert(new Set(), [draft("1", "draft")], nameOf)).toBe("Wren wrote a draft");
    expect(draftAlert(new Set(), [draft("1", "sent")], nameOf)).toBeNull();
    expect(draftAlert(new Set(), [draft("1", "draft"), draft("2", "draft")], nameOf)).toBe("2 new drafts to send");
  });

  test("a finished reply alerts unless that chat is open", () => {
    const done = { kind: "status", payload: { agentId: "a2", busy: false } } as const;
    expect(replyAlert(done, null, nameOf)).toBe("Moss replied");
    expect(replyAlert(done, "a2", nameOf)).toBeNull();
    expect(replyAlert({ kind: "status", payload: { agentId: "a2", busy: true } }, null, nameOf)).toBeNull();
  });
});

test("backoff doubles from 2 seconds and stops at 30", () => {
  expect([0, 1, 2, 3, 4, 10].map(backoff)).toEqual([2000, 4000, 8000, 16000, 30000, 30000]);
});

describe("mergeHistory", () => {
  test("keeps a reply that arrived while the history loaded", () => {
    const history = [msg(1, "hi"), msg(2, "old")];
    const live = [msg(3, "live reply")];
    expect(mergeHistory(history, live).map((m) => m.text)).toEqual(["hi", "old", "live reply"]);
  });

  test("a finished reply beats an older streaming copy", () => {
    const history = [msg(1, "Final reply", { status: "done" })];
    const live = [msg(1, "Fin", { status: "streaming" })];
    expect(mergeHistory(history, live)[0].text).toBe("Final reply");
  });

  test("a longer streaming or newer live copy wins over the history's", () => {
    const history = [msg(1, "par", { status: "streaming" }), msg(2, "draft", { updatedAt: 5 })];
    const live = [msg(1, "partial", { status: "streaming" }), msg(2, "stale", { updatedAt: 2 })];
    expect(mergeHistory(history, live).map((m) => m.text)).toEqual(["partial", "draft"]);
  });
});

test("only hands-free mode can submit a final transcript before the audio state settles", () => {
  expect(canSubmit("listening", true, true, false)).toBe(true);
  expect(canSubmit("finishing", true, true, false)).toBe(true);
  expect(canSubmit("listening", false, true, false)).toBe(false);
  expect(canSubmit("listening", true, true, true)).toBe(false);
  expect(canSubmit("waiting", true, true, false)).toBe(false);
  expect(canSubmit("idle", false, false, true)).toBe(true);
});

test("typing works during a call, except while a reply is on its way", () => {
  expect(canSubmit("listening", false, false, false)).toBe(false);
  for (const phase of ["idle", "listening", "speaking"] as const) expect(canSubmit(phase, true, false, true)).toBe(true);
  for (const phase of ["waiting", "finishing"] as const) expect(canSubmit(phase, true, false, false)).toBe(false);
});

test("a call reads everything said, but not what was posted", () => {
  const said = msg(8, "When?", { role: "heard" });
  const spoken = [msg(9, "Let me look.", { role: "spoken", source: "8" }), msg(10, "It's at nine.", { role: "spoken", source: "8" })];
  expect(voiceAnswer([said, ...spoken, msg(11, "- 9:00 Review", { source: "8" })], 8, false)).toEqual({ text: "Let me look.\nIt's at nine.", over: true });
  expect(voiceAnswer([said, ...spoken, msg(11, "Lost the connection.", { role: "error", source: "8" })], 8, false)).toBeNull();
});

test("a call speaks complete sentences as they stream, holding back the tail and [post]", () => {
  const said = msg(8, "How much?", { role: "heard" });
  const part = (text: string, status: Message["status"] = "streaming") => msg(9, text, { role: "spoken", source: "8", status });
  expect(voiceAnswer([said, part("It costs $3.")], 8, true)).toBeUndefined();
  expect(voiceAnswer([said, part("It costs $3.50.")], 8, true)).toBeUndefined();
  expect(voiceAnswer([said, part("It costs $3.50. Want")], 8, true)).toEqual({ text: "It costs $3.50.", over: false });
  expect(voiceAnswer([said, part("It costs $3.50. Want")], 8, false)).toEqual({ text: "It costs $3.50.", over: false });
  expect(voiceAnswer([said, part("It costs $3.50. Want it?", "done")], 8, false)).toEqual({ text: "It costs $3.50. Want it?", over: true });

  // Cut at [post] case-insensitively without losing the already spoken prefix or reading what is posted.
  for (const full of [
    "First sentence. Second sentence.\n\n[post]\n- Milk\n- Eggs",
    "İt's done. [Post] https://example.com",
    "First sentence. [post]\n- Milk",
    "[post]\nThe plan",
  ]) {
    let prev = "";
    for (let i = 1; i <= full.length; i++) {
      const answer = voiceAnswer([said, part(full.slice(0, i))], 8, true);
      if (answer === undefined) continue;
      expect(answer).not.toBeNull();
      expect(answer!.over).toBe(false);
      expect(answer!.text.startsWith(prev)).toBe(true);
      expect(answer!.text.toLowerCase()).not.toContain("[post]");
      expect(answer!.text).not.toContain("Milk");
      expect(answer!.text).not.toContain("https://");
      expect(answer!.text).not.toContain("The plan");
      prev = answer!.text;
    }
    const postIdx = /\[post\]/i.exec(full)!.index;
    const before = full.slice(0, postIdx).trim();
    const macFinal = before || "I put it in the chat.";
    const done = voiceAnswer([said, part(macFinal, "done")], 8, false);
    expect(done).toEqual({ text: macFinal, over: true });
    expect(done!.text.startsWith(prev)).toBe(true);
  }

  // Done rows join with streaming rows that follow a tool call.
  const first = msg(9, "Let me look.", { role: "spoken", source: "8" });
  expect(voiceAnswer([said, first], 8, true)).toEqual({ text: "Let me look.", over: false });
  expect(voiceAnswer([said, first, msg(10, "It's", { role: "spoken", source: "8", status: "streaming" })], 8, true)).toEqual({ text: "Let me look.", over: false });
  expect(voiceAnswer([said, first, msg(10, "It's at nine. Want", { role: "spoken", source: "8", status: "streaming" })], 8, true)).toEqual({ text: "Let me look.\nIt's at nine.", over: false });
  expect(voiceAnswer([said, first, msg(10, "It's at nine. Want it?", { role: "spoken", source: "8" })], 8, false)).toEqual({ text: "Let me look.\nIt's at nine. Want it?", over: true });
});

test("two calls at once each get their own reply", () => {
  const [one, two] = [msg(8, "When?", { role: "heard" }), msg(9, "Where?", { role: "heard", status: "queued" })];
  const first = msg(10, "At nine.", { role: "spoken", source: "8" });
  const second = msg(12, "In the office.", { role: "spoken", source: "9" });
  expect(voiceAnswer([one, two, first], 8, true)).toEqual({ text: "At nine.", over: false });
  const started = [one, { ...two, status: "done" as const }, first, msg(11, "Lost the connection.", { role: "error", source: "8" })];
  expect(voiceAnswer(started.slice(0, 3), 8, true)).toEqual({ text: "At nine.", over: true });
  expect(voiceAnswer(started, 9, true)).toBeUndefined();
  expect(voiceAnswer([...started, second], 9, false)).toEqual({ text: "In the office.", over: true });
});

test("a typed message on a call gets its answer when another call comes in", () => {
  const typed = msg(8, "12 Elm St", { role: "user" });
  const other = msg(10, "Where?", { role: "heard", status: "queued" });
  expect(voiceAnswer([typed, msg(9, "Got. More", { status: "streaming" }), other], 8, true)).toBeUndefined();
  const started = [typed, msg(9, "Got it."), { ...other, status: "done" as const }];
  expect(voiceAnswer(started, 8, true)).toEqual({ text: "Got it.", over: true });
  const theirs = [msg(11, "In the office.", { role: "spoken", source: "10" }), msg(12, "5 Main St", { source: "10" })];
  expect(voiceAnswer([...started, ...theirs], 8, false)).toEqual({ text: "Got it.", over: true });
});

test("a call carries on around the familiar's other work", () => {
  const said = msg(8, "When?", { role: "heard" });
  const spoken = msg(12, "At nine.", { role: "spoken", source: "8" });
  const other = msg(9, "The ritual is done.");
  expect(voiceAnswer([{ ...said, status: "queued" }, other], 8, true)).toBeUndefined();
  expect(voiceAnswer([said, other, spoken], 8, true)).toEqual({ text: "At nine.", over: false });
  const next = msg(11, "From Telegram", { role: "user", status: "queued" });
  expect(voiceAnswer([said, other, next, spoken], 8, true)).toEqual({ text: "At nine.", over: false });
  expect(voiceAnswer([said, other, { ...next, status: "done" }, spoken], 8, true)).toEqual({ text: "At nine.", over: true });
});

test("only new output resets the voice chat wait", () => {
  const part = msg(9, "The", { status: "streaming" });
  const progress = voiceProgress([part], 8);
  expect(voiceProgress([part], null)).toBeNull();
  expect(voiceProgress([{ ...part }], 8)).toBe(progress);
  expect(voiceProgress([{ ...part, text: "The answer" }], 8)).not.toBe(progress);
  expect(voiceProgress([part, msg(10, "The")], 8)).not.toBe(progress);
  expect(voiceProgress([part], 11)).toBe(voiceProgress([], 11));
  // Another call's question can come in after the reply starts.
  const other = msg(10, "Where?", { role: "heard", status: "queued" });
  expect(voiceProgress([{ ...part, text: "The answer" }, other], 8)).not.toBe(voiceProgress([part, other], 8));
});

test("voice waits for the final reply and stops when another prompt intervenes", () => {
  const prompt = msg(8, "When?", { role: "user" });
  const response = msg(9, "Tomorrow");
  expect(voiceAnswer([prompt, response], 8, true)).toBeUndefined();
  expect(voiceAnswer([prompt, { ...response, status: "streaming" }], 8, false)).toBeUndefined();
  expect(voiceAnswer([prompt, response], 8, false)).toEqual({ text: "Tomorrow", over: true });
  expect(voiceAnswer([prompt, response, msg(10, "Part", { status: "interrupted" })], 8, false)).toBeNull();
  expect(voiceAnswer([prompt, response, { ...prompt, id: 10 }], 8, false)).toBeNull();
  expect(voiceAnswer([prompt, { ...response, role: "error" }], 8, false)).toBeNull();
  expect(voiceAnswer([{ ...prompt, status: "paused" }, response], 8, false)).toBeNull();
});

test("progress distinguishes an unfinished reply from a completed turn", () => {
  expect(messageStatus("stopped")).toBe("Stopped");
  expect(messageStatus("cancelled")).toBe("Cancelled");
  expect(messageStatus("done")).toBe("");
});

test("phone file upload is padded base64 and refuses large files before sending", async () => {
  const file = new File([new Uint8Array([0, 255])], "photo.jpg");
  expect(await encodeFile(file)).toEqual({ name: "photo.jpg", data: "AP8=" });
  await expect(encodeFile(new File([new Uint8Array(4 * 1024 * 1024 + 1)], "big"))).rejects.toThrow("4 MB");
});

test("large photos fit the long edge without stretching or enlarging them", () => {
  expect(scaledPhoto(4032, 3024)).toEqual({ width: 2048, height: 1536 });
  expect(scaledPhoto(3024, 4032)).toEqual({ width: 1536, height: 2048 });
  expect(scaledPhoto(900, 700)).toEqual({ width: 900, height: 700 });
});

test("a labeled international call target opens only a plain number", () => {
  expect(callNumber("Ask for the owner.\nCall: +1 (212) 555-0103")).toBe("+12125550103");
  expect(callNumber("Phone: +442071234567")).toBe("+442071234567");
  for (const input of ["+12125550103", "911", "+01234567", "*72+12125550103", "+12125550103;23", "+12125550103,98", "+12125550103#",
    "tel:+12125550103", "+12125550103%23", "+12125550103 ext 2", "+1234567890123456"]) {
    expect(callNumber(input === "+12125550103" ? input : "Call: " + input)).toBeNull();
  }
});

describe("plainPreview", () => {
  test("preserves literal punctuation, underscores, negative numbers, links, and code blocks", () => {
    expect(plainPreview("-12% change since yesterday")).toBe("-12% change since yesterday");
    expect(plainPreview("Run `log_in --dry_run` before deploy.")).toBe("Run log_in --dry_run before deploy.");
    expect(plainPreview("See [release notes](https://example.com/notes).")).toBe("See release notes.");
    expect(plainPreview("Openings: Tuesday at **9:30** and Thursday at **2:00**.")).toBe("Openings: Tuesday at 9:30 and Thursday at 2:00.");
    expect(plainPreview("```sh\nbun run build\n```")).toBe("bun run build");
    expect(plainPreview("```\n   \n```")).toBe("Code snippet");
  });
});

describe("sheetDismissMotion", () => {
  test("recentDragVelocity decays after pause, ignores <3px lift tremors, and catches reversals", () => {
    const samples = [
      { y: 100, t: 0 },
      { y: 160, t: 40 },
      { y: 215, t: 80 },
    ];
    expect(recentDragVelocity(samples, 85)).toBeCloseTo(115 / 80, 2);
    expect(recentDragVelocity(samples, 200)).toBe(0);
    expect(recentDragVelocity([{ y: 200, t: 0 }, { y: 150, t: 40 }], 45)).toBeLessThan(0);
    // 1px capacitive lift tremor at the end of a fast downward swipe must keep downward velocity.
    const tremor = [
      { y: 0, t: 0 },
      { y: 40, t: 25 },
      { y: 80, t: 50 },
      { y: 79, t: 58 },
    ];
    expect(recentDragVelocity(tremor, 60)).toBeGreaterThan(1.0);
    // Small sub-3px finger-lift tremors after a pause must report 0 (no false fling or cancel).
    const pausedDownTremor = [
      { y: 0, t: 0 },
      { y: 110, t: 100 },
      { y: 110, t: 300 },
      { y: 112, t: 308 },
    ];
    const pausedUpTremor = [
      { y: 0, t: 0 },
      { y: 110, t: 100 },
      { y: 110, t: 300 },
      { y: 107.5, t: 308 },
    ];
    expect(recentDragVelocity(pausedDownTremor, 310)).toBe(0);
    expect(recentDragVelocity(pausedUpTremor, 310)).toBe(0);
    // Drag down 80px then reverse upward 30px within 85ms: must report negative upward speed, not downward fling.
    const reversed = [
      { y: 0, t: 0 },
      { y: 80, t: 55 },
      { y: 50, t: 85 },
    ];
    expect(recentDragVelocity(reversed, 85)).toBeCloseTo(-1, 2);
  });

  test("paused releases ease-in from rest and moving/short fast releases match initial physical speed", () => {
    const paused = sheetDismissMotion(205, 0);
    expect(paused.flung).toBe(false);
    expect(paused.easing).toBe("cubic-bezier(0.32, 0, 0.67, 0)");

    for (const [dist, v] of [
      [205, 0.4],
      [205, 1.4],
      [205, 2.5],
      [80, 4.0],
      [80, 6.0],
      [40, 6.0],
      [20, 6.0],
    ] as const) {
      const m = sheetDismissMotion(dist, v);
      expect(m.flung).toBe(true);
      const match = /^cubic-bezier\(0\.2, ([\d.]+), 0\.3, 1\)$/.exec(m.easing);
      expect(match).not.toBeNull();
      const y1 = Number(match![1]);
      const initialPhysicalSpeed = (y1 / 0.2) * (dist / m.duration);
      expect(Math.abs(initialPhysicalSpeed - v)).toBeLessThan(0.05);
    }
  });
});

describe("mergeRestoredDraft", () => {
  test("preserves exact chronological order across multiple restores and handles attachments", () => {
    const fileA = new File(["a"], "a.txt", { type: "text/plain" });
    const fileB = new File(["b"], "b.txt", { type: "text/plain" });

    // Restore A (seq 1) then B (seq 2) into current draft C -> must produce exact A\nB\nC.
    const first = mergeRestoredDraft(
      { text: "C", file: null, resized: false },
      { text: "A", file: fileA, resized: true, seq: 1 },
    );
    expect(first.ok).toBe(true);
    if (!first.ok) throw new Error("expected ok");
    expect(first.draft).toEqual({ text: "A\nC", file: fileA, resized: true });

    const second = mergeRestoredDraft(
      first.draft,
      { text: "B", file: fileB, resized: false, seq: 2 },
      { segments: first.segments },
    );
    expect(second.ok).toBe(true);
    if (!second.ok) throw new Error("expected ok");
    expect(second.draft).toEqual({ text: "A\nB\nC", file: fileA, resized: true });

    // Explicit replace swaps attachment while preserving exact chronological text order.
    const replaced = mergeRestoredDraft(
      { text: "New thought", file: fileB, resized: false },
      { text: "Failed send", file: fileA, resized: true, seq: 1 },
      { fileMode: "replace" },
    );
    expect(replaced.ok).toBe(true);
    if (!replaced.ok) throw new Error("expected ok");
    expect(replaced.draft).toEqual({ text: "Failed send\nNew thought", file: fileA, resized: true });

    // text-only restores failed text without replacing the composer's current attachment.
    const textOnly = mergeRestoredDraft(
      { text: "New thought", file: fileB, resized: false },
      { text: "Failed send", file: fileA, resized: true, seq: 1 },
      { fileMode: "text-only" },
    );
    expect(textOnly.ok).toBe(true);
    if (!textOnly.ok) throw new Error("expected ok");
    expect(textOnly.draft).toEqual({ text: "Failed send\nNew thought", file: fileB, resized: false });
  });

  test("preserves chronological seq order for auto-restored A->B, reverse B->A restores, and edits inside either segment", () => {
    const queued = insertFailedDraft(
      insertFailedDraft([], { text: "B", file: null, resized: false, seq: 2 }),
      { text: "A", file: null, resized: false, seq: 1 },
    );
    expect(queued.map((q) => q.text)).toEqual(["A", "B"]);

    // Case 1: A (seq 1) auto-restores into an empty composer, then B (seq 2) fails and is restored -> A\nB (never B\nA).
    const autoRestoredA = mergeRestoredDraft(
      { text: "A", file: null, resized: false },
      { text: "B", file: null, resized: false, seq: 2 },
      { segments: [{ seq: 1, text: "A" }] },
    );
    expect(autoRestoredA.ok).toBe(true);
    if (!autoRestoredA.ok) throw new Error("expected ok");
    expect(autoRestoredA.draft.text).toBe("A\nB");

    // Case 2: B (seq 2) fails and is restored into C BEFORE A (seq 1) fails -> restoring A lands before B (A\nB\nC).
    const bIntoC = mergeRestoredDraft(
      { text: "C", file: null, resized: false },
      { text: "B", file: null, resized: false, seq: 2 },
    );
    expect(bIntoC.ok).toBe(true);
    if (!bIntoC.ok) throw new Error("expected ok");
    expect(bIntoC.draft.text).toBe("B\nC");
    const aAfterB = mergeRestoredDraft(
      bIntoC.draft,
      { text: "A", file: null, resized: false, seq: 1 },
      { segments: bIntoC.segments },
    );
    expect(aAfterB.ok).toBe(true);
    if (!aAfterB.ok) throw new Error("expected ok");
    expect(aAfterB.draft.text).toBe("A\nB\nC");

    // Case 3: Edit suffix C -> C! after restoring A -> restoring B gives A\nB\nC!.
    const afterA = mergeRestoredDraft(
      { text: "C", file: null, resized: false },
      queued[0],
    );
    expect(afterA.ok).toBe(true);
    if (!afterA.ok) throw new Error("expected ok");
    const editedSuffix = reconcileDraftSegments("A\nC!", afterA.segments);
    const afterB = mergeRestoredDraft(
      { text: "A\nC!", file: null, resized: false },
      queued[1],
      { segments: editedSuffix },
    );
    expect(afterB.ok).toBe(true);
    if (!afterB.ok) throw new Error("expected ok");
    expect(afterB.draft.text).toBe("A\nB\nC!");

    // Case 4: Edit restored prefix A -> A fixed while suffix C stays intact -> restoring B gives A fixed\nB\nC!
    const editedPrefix = reconcileDraftSegments("A fixed\nC", afterA.segments);
    const afterBEditedPrefix = mergeRestoredDraft(
      { text: "A fixed\nC", file: null, resized: false },
      queued[1],
      { segments: editedPrefix },
    );
    expect(afterBEditedPrefix.ok).toBe(true);
    if (!afterBEditedPrefix.ok) throw new Error("expected ok");
    expect(afterBEditedPrefix.draft.text).toBe("A fixed\nB\nC");
  });

  test("refuses to merge drafts that would exceed the 20,000-character message limit", () => {
    const big = "x".repeat(10_000);
    const merged = mergeRestoredDraft(
      { text: big, file: null, resized: false },
      { text: big, file: null, resized: false },
    );
    expect(merged.ok).toBe(false);
    if (merged.ok) throw new Error("expected refusal");
    expect(merged.error).toContain("20,000");
  });
});

describe("currentModel", () => {
  const models = [
    { id: "opus", name: "Opus", description: "", isDefault: false },
    { id: "sonnet", name: "Sonnet", description: "", isDefault: true },
  ];

  test("marks the saved model, else the one that ran, else the default", () => {
    expect(currentModel(models, "opus", "claude-sonnet-5-5")).toBe("opus");
    expect(currentModel(models, null, "claude-opus-5-5")).toBe("opus");
    expect(currentModel(models, null, null)).toBe("sonnet");
    expect(currentModel([], null, null)).toBe("");
  });
});
