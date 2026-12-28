import { expect, test } from "bun:test";
import { grokBotLink, grokBotMessage } from "./outside";

test("the Grok Bot link carries the whole message", () => {
  const message = grokBotMessage("https://studio.tail1234.ts.net:10000/mcp");
  expect(message).toContain("https://studio.tail1234.ts.net:10000/mcp and");
  const link = new URL(grokBotLink(message));
  expect(link.protocol).toBe("grokbot:");
  expect(link.searchParams.get("text")).toBe(message);
});
