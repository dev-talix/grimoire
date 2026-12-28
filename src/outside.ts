import type { OutsideAccess } from "./api";

export const ACCESS: { value: OutsideAccess; label: string; about: string }[] = [
  { value: "read", label: "Read", about: "See your familiars and read their current chats with you." },
  { value: "message", label: "Message", about: "Read, and also message familiars that have workspace access. Familiars with full access stay out of reach." },
  { value: "full", label: "Full", about: "Read, and also message every familiar. One with full access can run commands on this Mac without asking you." },
];

export const accessLabel = (access: OutsideAccess) => ACCESS.find((a) => a.value === access)!.label;

/** What to tell Grok Bot. It adds MCP servers from its chat. */
export const grokBotMessage = (url: string) => `Add the MCP server ${url} and connect it. Name it Grimoire.`;

/** Opens the Grok Bot desktop app with `message` in the box. */
export const grokBotLink = (message: string) => `grokbot://app/v1/prompt?text=${encodeURIComponent(message)}`;

export const GROK_BOT_PAGE = "https://x.ai/bot";
