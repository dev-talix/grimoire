import { expect, test } from "bun:test";
import { macAddress, pairingText, parsePairing } from "./pairing";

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
