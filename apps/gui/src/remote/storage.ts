import type { HubStore, PairingRecord } from "./types.ts";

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

function deriveRecordId(record: PairingRecord, usedIds: ReadonlySet<string>): string {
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

function sanitizeRecord(record: PairingRecord, id: string): PairingRecord {
  const { hubId: rawHubId, ...rest } = record as PairingRecord & { alias?: unknown };
  delete (rest as { alias?: unknown }).alias;
  const hubId = typeof rawHubId === "string" ? rawHubId.trim() : "";
  return {
    ...rest,
    id,
    ...(hubId ? { hubId } : {}),
  };
}

function normalizeStore(raw: unknown): HubStore | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as { activeId?: unknown; hubs?: unknown };
  if (!Array.isArray(obj.hubs)) return null;
  const requestedActive = typeof obj.activeId === "string" ? obj.activeId.trim() : "";
  const usedIds = new Set<string>();
  const seenHubIds = new Map<string, number>();
  const hubs: PairingRecord[] = [];
  for (const item of obj.hubs) {
    if (!item || typeof item !== "object") continue;
    const rec = item as PairingRecord;
    if (typeof rec.token !== "string" && typeof rec.host !== "string") continue;
    const id = deriveRecordId(rec, usedIds);
    usedIds.add(id);
    const cleaned = sanitizeRecord(rec, id);
    if (cleaned.hubId) {
      const prevIdx = seenHubIds.get(cleaned.hubId);
      if (prevIdx !== undefined) {
        if (cleaned.id === requestedActive) hubs[prevIdx] = cleaned;
        continue;
      }
      seenHubIds.set(cleaned.hubId, hubs.length);
    }
    hubs.push(cleaned);
  }
  const activeId = hubs.some((h) => h.id === requestedActive) ? requestedActive : (hubs[0]?.id ?? "");
  return { activeId, hubs };
}

function hasSameIdentity(existing: PairingRecord, incoming: PairingRecord): boolean {
  const exHubId = existing.hubId?.trim();
  const inHubId = incoming.hubId?.trim();
  if (exHubId && inHubId && exHubId === inHubId) return true;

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

/** Strips trailing `.local` / `.lan` suffixes from a raw hostname. */
export function cleanHostName(rawHost: string): string {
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
    // ignore corrupt v2 store
  }

  return { activeId: "", hubs: [] };
}

export function upsertHubRecord(store: HubStore, record: PairingRecord, activate = true): HubStore {
  const matchedIndices: number[] = [];
  for (let i = 0; i < store.hubs.length; i += 1) {
    if (hasSameIdentity(store.hubs[i], record)) matchedIndices.push(i);
  }
  if (matchedIndices.length > 0) {
    const firstIdx = matchedIndices[0];
    const existing = store.hubs[firstIdx];
    const id = existing.id || deriveRecordId(record, new Set(store.hubs.map((h) => h.id ?? "")));
    const mergedHubId = record.hubId?.trim() || existing.hubId?.trim() || undefined;
    const merged = sanitizeRecord(
      {
        ...existing,
        ...record,
        ...(mergedHubId ? { hubId: mergedHubId } : {}),
      },
      id,
    );
    const matchedSet = new Set(matchedIndices);
    const hubs: PairingRecord[] = [];
    for (let i = 0; i < store.hubs.length; i += 1) {
      if (i === firstIdx) hubs.push(merged);
      else if (!matchedSet.has(i)) hubs.push(store.hubs[i]);
    }
    const activeId = activate ? id : (hubs.some((h) => h.id === store.activeId) ? store.activeId : id);
    return { activeId, hubs };
  }

  const usedIds = new Set(store.hubs.map((h) => h.id).filter((x): x is string => Boolean(x)));
  const id = deriveRecordId(record, usedIds);
  const nextRecord = sanitizeRecord(record, id);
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

export function setActiveHubId(store: HubStore, hostId: string): HubStore {
  if (!store.hubs.some((h) => h.id === hostId)) return store;
  return { ...store, activeId: hostId };
}
