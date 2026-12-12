import { invoke } from "@tauri-apps/api/core";

export type MailboxSource = "gmail" | "slack";

/** A connected source as Grimoire keeps it. The account record contains no credentials. */
export interface MailboxAccount {
  /** The Gmail address or the Slack user name. */
  account: string;
  /** The Slack workspace's name. */
  team?: string;
  userId?: string;
}

export interface MailboxStatus {
  gmail: MailboxAccount | null;
  slack: MailboxAccount | null;
}

/** One line a read returns: plain text, and an https link when there's a safe one. */
export interface MailboxItem {
  title: string;
  detail: string;
  url: string | null;
}

/** A source as a familiar's settings show it: whether it's connected, and on for this familiar. */
export interface FamiliarSource {
  source: MailboxSource;
  name: string;
  description: string;
  account: MailboxAccount | null;
  on: boolean;
}

export const mailbox = {
  status: () => invoke<MailboxStatus>("mailbox_status"),
  connectGmail: (clientId: string, clientSecret: string) => invoke<MailboxStatus>("mailbox_connect_gmail", { clientId, clientSecret }),
  connectSlack: (token: string) => invoke<MailboxStatus>("mailbox_connect_slack", { token }),
  disconnect: (source: MailboxSource) => invoke<MailboxStatus>("mailbox_disconnect", { source }),
  preview: (source: MailboxSource) => invoke<MailboxItem[]>("mailbox_preview", { source }),
  /** Every source for a familiar, or for a new one (all off) when `agentId` is null. */
  agentTools: (agentId: string | null) => invoke<FamiliarSource[]>("agent_mailbox_tools", { agentId }),
  setAgentTools: (agentId: string, rows: FamiliarSource[]) =>
    invoke<void>("set_agent_mailbox_tools", { agentId, sources: Object.fromEntries(rows.filter((m) => m.on).map((m) => [m.source, m.account])) }),
};

/** What a familiar's settings say under a source. */
export function familiarSourceLine(source: FamiliarSource): string {
  return source.account ? `${accountLine(source.account)} · ${source.description}` : "Connect it in Settings, under Channels, first";
}

/** "me@example.com", or "grace in Acme" for Slack. */
export function accountLine(account: MailboxAccount): string {
  return account.team ? `${account.account} in ${account.team}` : account.account;
}
