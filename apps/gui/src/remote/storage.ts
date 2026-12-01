import type { HubStore, PairingRecord } from "./types.ts";

const PAIRING_KEY_V1 = "crossagents.mobile.pairing.v1";
const HUBS_KEY_V2 = "crossagents.mobile.hubs.v2";

function getStorage(): Storage | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

function normalizeUrl(url?: string): string {
  const trimmed = url?.trim().replace(/\/+$/, "") ?? "";
  if (!trimmed) return "";
  try {
    const u = new URL(trimmed);
    return `${u.protocol.toLowerCase()}//${u.host.toLowerCase()}${u.pathname.replace(/\/+$/, "")}`;
  } catch {
    return trimmed.toLowerCase();
  }
}

function deriveHubId(record: PairingRecord, usedIds: ReadonlySet<string>): string {
  const candidates: string[] = [];
  if (record.id?.trim()) candidates.push(record.id.trim());
  if (record.mode === "direct" && record.baseUrl?.trim()) {
    candidates.push(`direct:${normalizeUrl(record.baseUrl)}`);
  }
  if (record.deviceId?.trim() && record.deviceId.trim() !== "direct-client") {
    candidates.push(record.deviceId.trim());
  }
  if (record.endpoint?.trim()) candidates.push(record.endpoint.trim());
  if (record.deviceId?.trim()) candidates.push(record.deviceId.trim());
  if (record.host?.trim()) candidates.push(record.host.trim());

  const base = candidates[0] || "hub";
  for (const c of candidates) {
    if (!usedIds.has(c)) return c;
  }
  let n = 2;
  while (usedIds.has(`${base}-${n}`)) n += 1;
  return `${base}-${n}`;
}

function normalizeStore(raw: unknown): HubStore | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as { activeId?: unknown; hubs?: unknown };
  if (!Array.isArray(obj.hubs)) return null;
  const usedIds = new Set<string>();
  const hubs: PairingRecord[] = [];
  for (const item of obj.hubs) {
    if (!item || typeof item !== "object") continue;
    const rec = item as PairingRecord;
    if (typeof rec.token !== "string" && typeof rec.host !== "string") continue;
    const id = deriveHubId(rec, usedIds);
    usedIds.add(id);
    const trimmedAlias = rec.alias?.trim();
    const { alias: _dropAlias, ...rest } = rec;
    hubs.push({
      ...rest,
      id,
      ...(trimmedAlias ? { alias: trimmedAlias } : {}),
    });
  }
  const requestedActive = typeof obj.activeId === "string" ? obj.activeId.trim() : "";
  const activeId = hubs.some((h) => h.id === requestedActive) ? requestedActive : (hubs[0]?.id ?? "");
  return { activeId, hubs };
}

function hasSameIdentity(existing: PairingRecord, incoming: PairingRecord): boolean {
  const inId = incoming.id?.trim();
  if (inId && existing.id === inId) return true;

  if (existing.mode === "iroh" && incoming.mode === "iroh") {
    const exEp = existing.endpoint?.trim();
    const inEp = incoming.endpoint?.trim();
    if (exEp && inEp) return exEp === inEp;
  }

  if (existing.mode === "direct" && incoming.mode === "direct") {
    const exUrl = normalizeUrl(existing.baseUrl);
    const inUrl = normalizeUrl(incoming.baseUrl);
    if (exUrl && inUrl) return exUrl === inUrl;
  }

  const exDev = existing.deviceId?.trim();
  const inDev = incoming.deviceId?.trim();
  if (exDev && inDev && inDev !== "direct-client" && exDev !== "direct-client") {
    if (existing.mode === incoming.mode && exDev === inDev) return true;
  }

  return false;
}

/** Strips trailing `.local` / `.lan` suffixes from a raw hostname and prefers a trimmed custom alias. */
export function cleanHostName(rawHost: string, alias?: string): string {
  const trimmedAlias = alias?.trim();
  if (trimmedAlias) return trimmedAlias;
  const trimmedHost = rawHost.trim();
  if (!trimmedHost) return "";
  const cleaned = trimmedHost.replace(/\.(local|lan)\.?$/i, "").trim();
  return cleaned || trimmedHost;
}

export function saveHubStore(store: HubStore): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.setItem(HUBS_KEY_V2, JSON.stringify(store));
    if (store.hubs.length === 0) {
      storage.removeItem(PAIRING_KEY_V1);
    }
  } catch {
    // ignore storage quota errors
  }
}

export function loadHubStore(): HubStore {
  const storage = getStorage();
  if (!storage) return { activeId: "", hubs: [] };
  try {
    const rawV2 = storage.getItem(HUBS_KEY_V2);
    if (rawV2) {
      const parsed = normalizeStore(JSON.parse(rawV2));
      if (parsed) return parsed;
    }
  } catch {
    // fall through to v1 migration
  }

  try {
    const rawV1 = storage.getItem(PAIRING_KEY_V1);
    if (rawV1) {
      const rec = JSON.parse(rawV1) as PairingRecord | null;
      if (rec && typeof rec === "object" && (typeof rec.token === "string" || typeof rec.host === "string")) {
        const id = rec.id?.trim() || rec.deviceId?.trim() || deriveHubId(rec, new Set());
        const migrated: HubStore = {
          activeId: id,
          hubs: [{ ...rec, id }],
        };
        saveHubStore(migrated);
        return migrated;
      }
    }
  } catch {
    // ignore corrupt v1 record
  }

  return { activeId: "", hubs: [] };
}

export function upsertHubRecord(store: HubStore, record: PairingRecord, activate = true): HubStore {
  const idx = store.hubs.findIndex((h) => hasSameIdentity(h, record));
  if (idx >= 0) {
    const existing = store.hubs[idx];
    const id = existing.id || deriveHubId(record, new Set(store.hubs.map((h) => h.id ?? "")));
    const nextAlias = record.alias !== undefined ? (record.alias.trim() || undefined) : existing.alias;
    const { alias: _dropPrev, ...prevRest } = existing;
    const { alias: _dropIn, ...inRest } = record;
    const merged: PairingRecord = {
      ...prevRest,
      ...inRest,
      id,
      ...(nextAlias ? { alias: nextAlias } : {}),
    };
    const hubs = store.hubs.map((h, i) => (i === idx ? merged : h));
    const activeId = activate ? id : (hubs.some((h) => h.id === store.activeId) ? store.activeId : id);
    return { activeId, hubs };
  }

  const usedIds = new Set(store.hubs.map((h) => h.id).filter((x): x is string => Boolean(x)));
  const id = deriveHubId(record, usedIds);
  const trimmedAlias = record.alias?.trim();
  const { alias: _dropIn, ...inRest } = record;
  const nextRecord: PairingRecord = {
    ...inRest,
    id,
    ...(trimmedAlias ? { alias: trimmedAlias } : {}),
  };
  const hubs = [...store.hubs, nextRecord];
  const activeId = activate ? id : (hubs.some((h) => h.id === store.activeId) ? store.activeId : id);
  return { activeId, hubs };
}

export function removeHubRecord(store: HubStore, hostId: string): HubStore {
  const hubs = store.hubs.filter((h) => h.id !== hostId);
  const activeId =
    store.activeId === hostId || !hubs.some((h) => h.id === store.activeId)
      ? (hubs[0]?.id ?? "")
      : store.activeId;
  return { activeId, hubs };
}

export function renameHubRecord(store: HubStore, hostId: string, alias: string): HubStore {
  const trimmed = alias.trim();
  const hubs = store.hubs.map((h) => {
    if (h.id !== hostId) return h;
    const { alias: _prev, ...rest } = h;
    return trimmed ? { ...rest, alias: trimmed } : rest;
  });
  return { ...store, hubs };
}

export function setActiveHubId(store: HubStore, hostId: string): HubStore {
  if (!store.hubs.some((h) => h.id === hostId)) return store;
  return { ...store, activeId: hostId };
}

export function loadPairing(): PairingRecord | null {
  const store = loadHubStore();
  if (store.hubs.length === 0) return null;
  return store.hubs.find((h) => h.id === store.activeId) ?? store.hubs[0] ?? null;
}

export function savePairing(record: PairingRecord): void {
  const next = upsertHubRecord(loadHubStore(), record, true);
  saveHubStore(next);
}

export function clearPairing(): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.removeItem(HUBS_KEY_V2);
    storage.removeItem(PAIRING_KEY_V1);
  } catch {
    // ignore
  }
}
