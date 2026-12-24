/** A hosted MCP server Grimoire knows, as `connector_catalog` lists it. */
export interface CatalogEntry {
  id: string;
  name: string;
  url: string;
  description: string;
  /** Lowercase app names a template might use for it. */
  apps: string[];
  /** Set when an app name is also a common word, so a template's app name must equal one of `apps`. */
  exactApps: boolean;
  /** Set when the server can't sign in through the browser, so the person pastes a token. */
  tokenHelp: string | null;
  /** The service's own setup page for its MCP server. */
  docs: string | null;
}

/** A connector the person added. Tokens stay in the Keychain and never reach the webview. */
export interface Connector {
  id: string;
  name: string;
  url: string;
  catalogId: string | null;
  /** The MCP server name familiars see. */
  key: string;
  auth: "oauth" | "token" | null;
  /** Familiars that have it turned on. */
  agents: string[];
}

export interface NewConnector {
  catalogId?: string;
  url?: string;
  name?: string;
}

const normalize = (name: string) => name.toLowerCase().replace(/[^a-z0-9.]+/g, " ").trim();

/**
 * Catalog entries for the apps a template names, like "Linear" or "Jira Cloud", in the template's
 * order, each once. A template's app name matches when it equals one of an entry's app names, or
 * starts with one followed by a space, unless the entry sets `exactApps`.
 */
export function suggestConnectors(appNames: string[], catalog: CatalogEntry[]): CatalogEntry[] {
  const found: CatalogEntry[] = [];
  for (const raw of appNames) {
    const name = normalize(raw);
    if (!name) continue;
    const entry = catalog.find((e) => e.apps.some((app) => name === app || (!e.exactApps && name.startsWith(`${app} `))));
    if (entry && !found.includes(entry)) found.push(entry);
  }
  return found;
}

const queryWords = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);

/** Catalog entries whose name, description, or app names contain every word of `query`. */
export function filterCatalog(catalog: CatalogEntry[], query: string): CatalogEntry[] {
  const words = queryWords(query);
  return catalog.filter((e) => {
    const text = [e.name, e.description, ...e.apps].join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** A service people look for among connectors that Grimoire reaches another way, or can't reach yet. */
export interface Elsewhere {
  name: string;
  /** Its file in `assets/connectors`, without the ending. */
  logo: string;
  /** Other words people search for it by, lowercase. */
  keywords: string;
  /** What to do instead, or why there's nothing to add. */
  detail: string;
  /** The Settings section that has it, when there is one. */
  setup?: "local" | "url";
  section?: "channels" | "skills" | "links";
}

const MAC_APPS = "in a familiar's settings, under Mac apps";

export const ELSEWHERE: Elsewhere[] = [
  { name: "Gmail", logo: "gmail", keywords: "google mail email", detail: "Use Gmail headers for unread mail and rituals. To search Mail on this Mac, turn on Mail " + MAC_APPS + ".", section: "channels" },
  { name: "Slack", logo: "slack", keywords: "chat messages", detail: "Read mentions, search messages or run a ritual on a new mention.", section: "channels" },
  { name: "Google Calendar", logo: "google-calendar", keywords: "gcal events schedule", detail: "Add the Google account to the Calendar app on this Mac, then turn on Calendar " + MAC_APPS + "." },
  { name: "Outlook", logo: "outlook", keywords: "microsoft office 365 exchange email calendar", detail: "Add the account to Mail and Calendar on this Mac, then turn them on " + MAC_APPS + "." },
  { name: "Contacts", logo: "contacts", keywords: "address book people phone numbers", detail: "Turn on Contacts " + MAC_APPS + "." },
  { name: "Reminders", logo: "reminders", keywords: "todo tasks", detail: "Turn on Reminders " + MAC_APPS + "." },
  { name: "Messages", logo: "messages", keywords: "imessage sms texts mac messages", detail: "Grimoire can't read or send Messages yet." },
  { name: "Location", logo: "location", keywords: "gps where maps", detail: "Grimoire doesn't share your location with familiars." },
  { name: "Microsoft Teams", logo: "microsoft-teams", keywords: "teams chat", detail: "There's no Teams connector yet." },
  { name: "Tailscale", logo: "tailscale", keywords: "tailnet vpn", detail: "Grimoire uses Tailscale to link your Macs and phone. There's no connector for managing a tailnet.", section: "links" },
  { name: "Skills", logo: "skills", keywords: "skill plugin skill.md", detail: "Import your own SKILL.md files under Skills.", section: "skills" },
  { name: "Asana", logo: "asana", keywords: "tasks projects", detail: "Asana's MCP server only signs in apps registered in its developer console, so Grimoire can't sign in for you." },
  { name: "shadcn/ui", logo: "shadcn", keywords: "shadcn components registry", detail: "Use the shadcn/ui preset with your installed CLI.", setup: "local" },
  { name: "Convex", logo: "convex", keywords: "database backend", detail: "Use the Convex preset with your project's CLI.", setup: "local" },
  { name: "Mailgun", logo: "mailgun", keywords: "email sending", detail: "Use the Mailgun preset with your installed MCP server.", setup: "local" },
  { name: "Discord", logo: "discord", keywords: "webhook chat", detail: "Review and confirm messages to a Discord channel.", section: "channels" },
  { name: "WhatsApp", logo: "whatsapp", keywords: "whatsapp chat", detail: "Prepare a message for a contact and confirm it before sending.", section: "channels" },
  { name: "Custom MCP server", logo: "mcp", keywords: "private url remote", setup: "url", detail: "Add a trusted HTTPS endpoint for your own service." },
];

/** The `ELSEWHERE` entries a search matches. An empty search matches none, so the catalog stays short. */
export function filterElsewhere(query: string): Elsewhere[] {
  const words = queryWords(query);
  if (!words.length) return [];
  return ELSEWHERE.filter((e) => {
    const text = `${e.name} ${e.keywords}`.toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** The line under a connector's name. `names` maps familiar ids to names. */
export function connectorStatus(connector: Connector, names: Record<string, string>): string {
  if (!connector.auth) return "Not signed in";
  const on = connector.agents.map((id) => names[id]).filter(Boolean);
  const signed = connector.auth === "token" ? "Token saved" : "Signed in";
  return on.length ? `${signed}, on for ${on.join(", ")}` : `${signed}, not on for any familiar yet`;
}

/** The added connector for a catalog entry, whether it came from the catalog or was added by its URL. */
export function addedFor(entry: CatalogEntry, added: Connector[]): Connector | undefined {
  const same = (a: string, b: string) => {
    try {
      return new URL(a).href === new URL(b).href;
    } catch {
      return false;
    }
  };
  return added.find((c) => c.catalogId === entry.id || same(c.url, entry.url));
}

/** The connector ids a familiar should have on after turning `id` on or off. */
export function toggleId(ids: string[], id: string, on: boolean): string[] {
  return on ? (ids.includes(id) ? ids : [...ids, id]) : ids.filter((x) => x !== id);
}
