const port = "47621";

// Only an address and a single-use code travel in a QR image. Never a paired phone's token.
export function pairingText(origin: string, code: string) {
  return JSON.stringify({ origin, code });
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

export function parsePairing(value: string) {
  try {
    const { origin, code } = JSON.parse(value);
    if (typeof origin === "string" && typeof code === "string" && /^[A-HJ-NP-Z2-9]{8}$/.test(code)) {
      return { origin: macAddress(origin), code };
    }
  } catch { /* A QR code may belong to another app. */ }
  throw new Error("Scan the pairing code in Grimoire on your Mac.");
}
