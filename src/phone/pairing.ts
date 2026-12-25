const port = "47621";

export type Lan = { origins: string[]; pin: string };
export type Pairing = { origin: string; code: string; lan?: Lan };
export type Mode = "auto" | "lan" | "tailscale";
export type Routes = { mode: Mode; route: Exclude<Mode, "auto"> | null; hasLan: boolean; hasTailscale: boolean };

export function pairingText(origin: string, code: string, lan?: Lan | null) {
  return JSON.stringify({ origin, code, lan: lan ?? undefined });
}

function privateOrigin(value: unknown) {
  if (typeof value !== "string") return false;
  const host = /^https:\/\/([0-9.]+):47621$/.exec(value)?.[1];
  if (!host) return false;
  const parts = host.split(".");
  const [a, b] = parts.map(Number);
  return parts.length === 4 && parts.every((p) => String(Number(p)) === p && Number(p) <= 255)
    && (a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168));
}

export function macAddress(value: string, debug = false): string {
  const address = value.trim();
  const input = address.startsWith("http://") ? address : "http://" + address;
  const match = /^http:\/\/(\[[a-fA-F0-9:]+\]|[0-9.]+)(?::47621)?\/?$/.exec(input);
  if (match) {
    const host = match[1].toLowerCase();
    const parts = host.split(".");
    const v4 = parts.length === 4 && parts.every((p) => String(Number(p)) === p && Number(p) <= 255)
      && parts[0] === "100" && Number(parts[1]) >= 64 && Number(parts[1]) <= 127;
    if (v4 || host.startsWith("[fd7a:115c:a1e0:") || (debug && host === "127.0.0.1")) {
      try {
        return new URL("http://" + host + ":" + port).origin;
      } catch { /* Use the same guidance for a malformed IPv6 address. */ }
    }
  }
  throw new Error("Enter the Tailscale address shown in Settings under Phone on your Mac.");
}

export function parsePairing(value: string): Pairing {
  try {
    if (value.length > 1024) throw new Error();
    const { origin, code, lan } = JSON.parse(value);
    if (typeof origin === "string" && typeof code === "string" && /^[A-HJ-NP-Z2-9]{8}$/.test(code)) {
      if (lan === undefined) return { origin: macAddress(origin), code };
      if (typeof lan.pin === "string" && /^[a-f0-9]{64}$/.test(lan.pin)
        && Array.isArray(lan.origins) && lan.origins.length >= 1 && lan.origins.length <= 8 && lan.origins.every(privateOrigin)) {
        return { origin: origin ? macAddress(origin) : "", code, lan: { pin: lan.pin, origins: lan.origins } };
      }
    }
  } catch { /* A QR code may belong to another app. */ }
  throw new Error("Scan the pairing code in Grimoire on your Mac.");
}

/** The same details as the QR code, in a link that opens Grimoire on the phone. */
export function pairingLink(origin: string, code: string, lan?: Lan | null) {
  return "grimoire://pair?p=" + encodeURIComponent(pairingText(origin, code, lan));
}

/** `used` is the last code this phone paired with. A code works once, so its link is spent. */
export function parsePairingLink(link: string, used = ""): Pairing {
  let url: URL | undefined;
  try {
    if (link.length <= 2048) url = new URL(link);
  } catch { /* Handled below with the same message. */ }
  const payload = url?.searchParams.get("p");
  if (!url || url.protocol !== "grimoire:" || url.host !== "pair" || payload == null) {
    throw new Error("That isn't a Grimoire pairing link.");
  }
  let pairing: Pairing;
  try {
    pairing = parsePairing(payload);
  } catch {
    throw new Error("That pairing link is damaged. Copy a new one from your Mac.");
  }
  if (pairing.code === used) throw new Error("That pairing link was already used. Copy a new one from your Mac.");
  return pairing;
}
