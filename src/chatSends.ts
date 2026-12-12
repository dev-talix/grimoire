import { invoke } from "@tauri-apps/api/core";

export type ChatService = "discord" | "whatsapp";
/** How a confirmed message leaves: a Discord webhook, the WhatsApp app, or the WhatsApp Cloud API. */
export type ChatRoute = "webhook" | "app" | "api";
export type ChatSendState = "waiting" | "sending" | "sent" | "opened" | "discarded";

/** A place the person added. No secrets: webhook tokens stay in the Keychain. */
export interface ChatDestination {
  id: string;
  service: ChatService;
  label: string;
  /** Discord: the webhook id. WhatsApp: the number as digits. */
  address: string;
  /** Discord: the webhook's name. WhatsApp: the number as +digits. */
  detail: string;
  createdAt: number;
}

export interface WhatsappApi {
  phoneNumberId: string;
  number: string;
  name: string;
}

export interface ChatMessage {
  id: string;
  destinationId: string;
  text: string;
  drafted: string;
  agentId: string | null;
  note: string | null;
  state: ChatSendState;
  error: string | null;
  receipt: string | null;
  createdAt: number;
  closedAt: number | null;
  /** The familiar's name, when one prepared it. */
  from: string | null;
}

export interface ChatChannelsStatus {
  destinations: ChatDestination[];
  whatsappApi: WhatsappApi | null;
  messages: ChatMessage[];
}

export const chatChannels = {
  status: () => invoke<ChatChannelsStatus>("chat_channels_status"),
  addDiscord: (url: string, label: string) => invoke<ChatChannelsStatus>("chat_channels_add_discord", { url, label }),
  addWhatsapp: (name: string, number: string) => invoke<ChatChannelsStatus>("chat_channels_add_whatsapp", { name, number }),
  remove: (id: string) => invoke<ChatChannelsStatus>("chat_channels_remove", { id }),
  connectWhatsappApi: (phoneNumberId: string, token: string) => invoke<ChatChannelsStatus>("chat_channels_connect_whatsapp_api", { phoneNumberId, token }),
  disconnectWhatsappApi: () => invoke<ChatChannelsStatus>("chat_channels_disconnect_whatsapp_api"),
  compose: (destinationId: string, text: string) => invoke<ChatChannelsStatus>("chat_channels_compose", { destinationId, text }),
  edit: (id: string, text: string) => invoke<ChatChannelsStatus>("chat_channels_edit", { id, text }),
  discard: (id: string) => invoke<ChatChannelsStatus>("chat_channels_discard", { id }),
  /** Sends `text` to `destinationId` as shown. The app refuses when either changed since. */
  confirm: (id: string, destinationId: string, text: string, route: ChatRoute) =>
    invoke<ChatChannelsStatus>("chat_channels_confirm", { id, destinationId, text, route }),
};

export const SERVICE_NAMES: Record<ChatService, string> = { discord: "Discord", whatsapp: "WhatsApp" };
export const TEXT_LIMITS: Record<ChatService, number> = { discord: 2000, whatsapp: 4096 };

/** The ways a message to `destination` can go out. The Cloud API shows only once it is connected. */
export function routesFor(destination: ChatDestination, apiConnected: boolean): ChatRoute[] {
  if (destination.service === "discord") return ["webhook"];
  return apiConnected ? ["app", "api"] : ["app"];
}

/** The button for `route`, and what its confirming second click says. Both name the destination. */
export function routeButton(route: ChatRoute, destination: ChatDestination): { label: string; confirm: string } {
  const to = destination.label;
  if (route === "app") return { label: `Open in WhatsApp for ${to}`, confirm: `Open WhatsApp for ${to}?` };
  if (route === "api") return { label: `Send to ${to} from your business number`, confirm: `Send to ${to} from your business number?` };
  return { label: `Send to ${to} on Discord`, confirm: `Post to ${to} on Discord?` };
}

/** "Discord · Team chat (webhook Grimoire)" or "WhatsApp · Mom, +15550109999". */
export function destinationLine(destination: ChatDestination): string {
  const name = SERVICE_NAMES[destination.service];
  return destination.service === "discord" ? `${name} · ${destination.label} (webhook ${destination.detail})` : `${name} · ${destination.label}, ${destination.detail}`;
}

/** What happened to a closed message, in a few words. */
export function outcomeText(message: ChatMessage): string {
  if (message.state === "sent") return "Sent";
  if (message.state === "opened") return "Opened in WhatsApp";
  if (message.state === "discarded") return "Discarded";
  return message.state === "sending" ? "Sending…" : "Waiting for you";
}
