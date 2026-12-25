import { expect, test } from "bun:test";
import { macAddress, pairingLink, pairingText, parsePairing, parsePairingLink } from "./pairing";

test("a QR code carries a tailnet address and a one-time code", () => {
  for (const ip of ["100.64.1.2", "100.127.0.255", "[fd7a:115c:a1e0::1]"]) {
    const origin = "http://" + ip + ":47621";
    expect(macAddress(ip)).toBe(origin);
    expect(parsePairing(pairingText(origin, "ABCD2345"))).toEqual({ origin, code: "ABCD2345" });
  }
});

test("rejects unrelated QR codes, redirects, invalid addresses and non-tailnet targets", () => {
  for (const ip of ["100.63.1.2", "100.128.0.1", "100.64.2.256", "127.0.0.1", "100.64.1.2:80", "[::1]",
    "100.64.1.2@evil.example", "100.64.1.2/abc", "100.64.1.2?abc", "[fd7a:115c:a1e0:fffff::1]"]) {
    expect(() => parsePairing(pairingText(ip, "ABCD2345"))).toThrow();
  }
  expect(() => parsePairing("https://example.com")).toThrow();
  expect(() => parsePairing(pairingText("100.64.1.2", "ABCDEFG0"))).toThrow();
});

const pin = "0123456789abcdef".repeat(4);
const code = "ABCDEFG2";
test("one scanned identity supports nearby pairing with or without a Tailscale address", () => {
  const lan = { origins: ["https://192.168.10.21:47621", "https://10.0.0.3:47621", "https://172.31.1.5:47621"], pin };
  for (const origin of ["", "http://100.64.0.1:47621"]) {
    expect(parsePairing(pairingText(origin, code, lan))).toEqual({ origin, code, lan });
  }
});

test("rejects malformed LAN routes even with a valid fallback", () => {
  const valid = "https://10.0.0.3:47621";
  const invalid = ["http://10.0.0.3:47621", "https://10.0.0.3:443", "https://10.1:47621", valid + "/", valid + "@example.net",
    ...["1.2.3.4", "127.0.0.1", "172.32.1.1", "172.15.1.1", "10.0.00.1", "10.0.0.256", "169.254.0.1", "100.64.1.1"].map(ip => "https://" + ip + ":47621")];
  for (const origins of [[], Array(9).fill(valid), ...invalid.map(ip => [valid, ip])]) {
    expect(() => parsePairing(pairingText("100.65.1.1", code, { origins, pin }))).toThrow();
  }
  for (const bad of ["", "g".repeat(64), pin.slice(1)]) {
    expect(() => parsePairing(pairingText("", code, { origins: [valid], pin: bad }))).toThrow();
  }
  expect(() => parsePairing(pairingText("", code))).toThrow();
});

test("a pairing link opens with the same details as the QR code", () => {
  const origin = "http://100.64.0.1:47621";
  const link = pairingLink(origin, code);
  expect(link.startsWith("grimoire://pair?p=")).toBe(true);
  expect(parsePairingLink(link)).toEqual({ origin, code });
  const lan = { origins: ["https://192.168.10.21:47621"], pin };
  expect(parsePairingLink(pairingLink("", code, lan))).toEqual({ origin: "", code, lan });
});

test("rejects links that are not a pairing for Grimoire", () => {
  const payload = encodeURIComponent(pairingText("http://100.64.0.1:47621", code));
  for (const link of [
    "https://grimoire.example/pair?p=" + payload,
    "grimoire://open?p=" + payload,
    "grimoire://pair",
    "grimoire://pair?p=not-json",
    "grimoire://pair?p=" + encodeURIComponent(pairingText("http://100.64.0.1:47621", "short")),
    "grimoire://pair?p=" + "x".repeat(2100),
    "not a link",
  ]) {
    expect(() => parsePairingLink(link)).toThrow();
  }
});

test("a link this phone already paired with says it was used", () => {
  const link = pairingLink("http://100.64.0.1:47621", code);
  expect(() => parsePairingLink(link, code)).toThrow("already used");
  expect(parsePairingLink(link, "WXYZ6789").code).toBe(code);
});

test("reads the link the Mac's MCP server makes", () => {
  const hash = "%7B%22code%22%3A%22ABCD2345%22%2C%22origin%22%3A%22http%3A%2F%2F100.64.0.1%3A47621%22%7D";
  expect(parsePairingLink("grimoire://pair?p=" + hash)).toEqual({ origin: "http://100.64.0.1:47621", code: "ABCD2345" });
});
