import { describe, expect, test } from "bun:test";
import { accountLine } from "./mailbox";

describe("accountLine", () => {
  test("names the Slack workspace when there is one", () => {
    expect(accountLine({ account: "grace", team: "Acme" })).toBe("grace in Acme");
    expect(accountLine({ account: "me@example.com" })).toBe("me@example.com");
  });
});
