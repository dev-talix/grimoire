import { expect, test } from "bun:test";
import { alertMac, directory, type Mac } from "./directory";

function mac(id: string): Mac {
  return {
    id, installId: id, name: id, online: true, loaded: true, busy: [], targets: [{ name: id }],
    familiars: [{ id: "owl", name: "Owl", provider: "codex", model: null, avatar: { shape: "owl", eyes: "dot", color: "#123456" } }],
    showTab: () => {}, pending: () => 0, open: () => {}, summon: async () => "owl",
  };
}

test("a push selects its own pairing, even during startup or removal", () => {
  const a = mac("Studio");
  const b = mac("Air");
  const saved = [a, b];
  a.deviceId = "first";
  b.deviceId = "second";
  expect(alertMac([a], saved, "second")).toBeUndefined();
  expect(alertMac([a], saved)).toBeUndefined();
  expect(alertMac([a, b], saved, "second")).toBe(b);
  expect(alertMac([a, b], [a], "second")).toBeUndefined();
  expect(alertMac([a, b], [b])).toBe(b);
});

test("identical familiar ids on different Macs stay separate and an online direct pairing wins over a link", () => {
  const a = mac("Studio");
  const b = mac("Air");
  a.familiars.push({ ...b.familiars[0], id: "peer:Air:owl", home: { name: b.name, online: true } });
  a.targets!.push({ name: b.name, peerId: b.id, online: true });
  for (const order of [[a, b], [b, a]]) {
    const { rows, targets } = directory(order);
    expect(rows).toHaveLength(2);
    expect(rows.find(r => r.key === "Air:owl")?.mac.id).toBe("Air");
    expect(targets).toHaveLength(2);
    expect(targets.find(t => t.key === "Air")?.mac.id).toBe("Air");
  }
  b.online = false;
  expect(directory([a, b]).rows.find(r => r.key === "Air:owl")?.id).toBe("peer:Air:owl");
  a.online = false;
  expect(directory([a, b]).targets.every(t => !t.online)).toBe(true);
});
