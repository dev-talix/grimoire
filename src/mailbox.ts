import { invoke } from "@tauri-apps/api/core";

export type MailboxSource = "gmail" | "slack";

/** A connected source as Grimoire keeps it. The account record contains no credentials. */
export interface MailboxAccount {
  /** The Gmail address or the Slack user name. */
  account: string;
  /** The Slack workspace's name. */
  team?: string;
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

export const mailbox = {
  status: () => invoke<MailboxStatus>("mailbox_status"),
  connectGmail: (clientId: string, clientSecret: string) => invoke<MailboxStatus>("mailbox_connect_gmail", { clientId, clientSecret }),
  connectSlack: (token: string) => invoke<MailboxStatus>("mailbox_connect_slack", { token }),
  disconnect: (source: MailboxSource) => invoke<MailboxStatus>("mailbox_disconnect", { source }),
  preview: (source: MailboxSource) => invoke<MailboxItem[]>("mailbox_preview", { source }),
};

/** "me@example.com", or "grace in Acme" for Slack. */
export function accountLine(account: MailboxAccount): string {
  return account.team ? `${account.account} in ${account.team}` : account.account;
}
