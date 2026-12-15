import type { Familiar, Profile, Summon, Target } from "./api";

export interface Mac extends Profile {
  installId?: string;
  deviceId?: string;
  showTab: (tab: "chat" | "drafts" | "inbox") => void;
  online: boolean;
  loaded: boolean;
  familiars: Familiar[];
  targets?: Target[];
  busy: string[];
  pending: (id: string) => number;
  open: (id: string) => void;
  summon: (input: Summon) => Promise<string>;
}

export function alertMac(macs: Mac[], saved: Profile[], deviceId?: string) {
  if (!deviceId && saved.length !== 1) return;
  return macs.find(mac => deviceId
    ? mac.deviceId === deviceId && saved.some(profile => profile.id === mac.id)
    : mac.id === saved[0].id);
}

// A linked copy has the same home installation and familiar id as a direct one.
export function directory(macs: Mac[]) {
  const rows = new Map<string, Familiar & { key: string; mac: Mac; offline: boolean }>();
  const targets = new Map<string, Target & { key: string; mac: Mac }>();
  for (const mac of macs) {
    const home = mac.installId || "profile:" + mac.id;
    for (const f of mac.familiars) {
      const key = f.id.startsWith("peer:") ? f.id.slice(5) : home + ":" + f.id;
      const offline = !mac.online || f.home?.online === false;
      const prev = rows.get(key);
      if (!prev || (prev.offline && !offline) || (prev.offline === offline && prev.home && !f.home)) {
        rows.set(key, { ...f, key, mac, offline });
      }
    }
    for (const target of mac.targets ?? []) {
      const key = target.peerId || home;
      const online = mac.online && target.online !== false;
      const prev = targets.get(key);
      if (!prev || (!prev.online && online) || (prev.online === online && prev.peerId && !target.peerId)) {
        targets.set(key, { ...target, online, key, mac });
      }
    }
  }
  return {
    rows: [...rows.values()].sort((a, b) => (b.recent?.createdAt ?? 0) - (a.recent?.createdAt ?? 0)),
    targets: [...targets.values()],
  };
}
