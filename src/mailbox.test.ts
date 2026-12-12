import { describe, expect, test } from "bun:test";
import { accountLine, familiarSourceLine } from "./mailbox";

describe("accountLine", () => {
  test("names the Slack workspace when there is one", () => {
    expect(accountLine({ account: "grace", team: "Acme" })).toBe("grace in Acme");
    expect(accountLine({ account: "me@example.com" })).toBe("me@example.com");
  });
});

describe("familiarSourceLine", () => {
  test("asks for a connection before a source can be turned on", () => {
    const gmail = { source: "gmail" as const, name: "Gmail", description: "Read unread subjects and senders, never bodies", connected: false, on: false };
    expect(familiarSourceLine(gmail)).toBe("Connect it in Settings, under Channels, first");
    expect(familiarSourceLine({ ...gmail, connected: true })).toBe("Read unread subjects and senders, never bodies");
  });
});
