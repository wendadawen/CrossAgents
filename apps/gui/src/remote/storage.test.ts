import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import {
  cleanHostName,
  clearPairing,
  loadHubStore,
  loadPairing,
  removeHubRecord,
  renameHubRecord,
  saveHubStore,
  savePairing,
  setActiveHubId,
  upsertHubRecord,
} from "./storage.ts";
import type { PairingRecord } from "./types.ts";

function installMemoryStorage(): Map<string, string> {
  const map = new Map<string, string>();
  const mockStorage: Storage = {
    get length() {
      return map.size;
    },
    clear() {
      map.clear();
    },
    getItem(key: string) {
      return map.has(key) ? (map.get(key) ?? null) : null;
    },
    key(index: number) {
      return [...map.keys()][index] ?? null;
    },
    removeItem(key: string) {
      map.delete(key);
    },
    setItem(key: string, value: string) {
      map.set(key, String(value));
    },
  };
  Object.defineProperty(globalThis, "localStorage", {
    value: mockStorage,
    configurable: true,
    writable: true,
  });
  return map;
}

function makeIroh(overrides: Partial<PairingRecord> = {}): PairingRecord {
  return {
    mode: "iroh",
    endpoint: "ep-mac-a",
    relay: "https://relay.example.com/",
    host: "mac-a.local",
    deviceId: "dev-a",
    deviceName: "My iPhone",
    token: "cad_tok_a",
    pairedAt: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

function makeDirect(overrides: Partial<PairingRecord> = {}): PairingRecord {
  return {
    mode: "direct",
    baseUrl: "https://hub-a.example.com",
    host: "hub-a.example.com",
    deviceId: "direct-client",
    deviceName: "My Browser",
    token: "cad_direct_a",
    pairedAt: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

let backing: Map<string, string>;

beforeEach(() => {
  backing = installMemoryStorage();
});

test("loadHubStore returns empty store when nothing is persisted", () => {
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
  assert.equal(loadPairing(), null);
});

test("loadHubStore automatically migrates legacy v1 single pairing to v2", () => {
  const legacy = makeIroh();
  backing.set("crossagents.mobile.pairing.v1", JSON.stringify(legacy));

  const store = loadHubStore();
  assert.equal(store.activeId, "dev-a");
  assert.equal(store.hubs.length, 1);
  assert.equal(store.hubs[0].id, "dev-a");
  assert.equal(store.hubs[0].host, "mac-a.local");

  const rawV2 = backing.get("crossagents.mobile.hubs.v2");
  assert.ok(rawV2);
  assert.deepEqual(JSON.parse(rawV2), store);
  assert.equal(loadPairing()?.id, "dev-a");
});

test("upsertHubRecord adds Mac A and Mac B without overwriting either", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "Mac-A.local" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "Mac-B.local" }));

  assert.equal(store.hubs.length, 2);
  assert.equal(store.activeId, "dev-b");
  assert.deepEqual(
    store.hubs.map((h) => h.id),
    ["dev-a", "dev-b"],
  );
});

test("upsertHubRecord keeps distinct direct HTTPS hosts even when deviceId is direct-client", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeDirect({ baseUrl: "https://a.example.com/", host: "a.example.com" }));
  store = upsertHubRecord(store, makeDirect({ baseUrl: "https://b.example.com", host: "b.example.com" }));

  assert.equal(store.hubs.length, 2);
  assert.notEqual(store.hubs[0].id, store.hubs[1].id);
  assert.equal(store.activeId, store.hubs[1].id);
});

test("upsertHubRecord deduplicates by endpoint and deviceId while preserving id and alias", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a1", alias: "家里 Mac" }));
  const firstId = store.hubs[0].id;
  assert.equal(firstId, "dev-a1");

  // Re-pairing the same endpoint issues a new deviceId + token, must update in-place and preserve id + alias
  store = upsertHubRecord(
    store,
    makeIroh({ endpoint: "ep-a", deviceId: "dev-a2", token: "cad_new", host: "MacBook-Pro.local" }),
  );
  assert.equal(store.hubs.length, 1);
  assert.equal(store.hubs[0].id, "dev-a1");
  assert.equal(store.hubs[0].deviceId, "dev-a2");
  assert.equal(store.hubs[0].token, "cad_new");
  assert.equal(store.hubs[0].alias, "家里 Mac");

  // Updating by deviceId when endpoint is omitted also deduplicates
  store = upsertHubRecord(store, {
    mode: "iroh",
    host: "Mac-Renamed.local",
    deviceId: "dev-a2",
    deviceName: "My iPhone",
    token: "cad_new_2",
    pairedAt: "2026-12-01T11:00:00Z",
  });
  assert.equal(store.hubs.length, 1);
  assert.equal(store.hubs[0].host, "Mac-Renamed.local");
  assert.equal(store.hubs[0].token, "cad_new_2");
});

test("setActiveHubId and renameHubRecord switch and rename hosts cleanly", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "mac-a.local" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "linux-gpu.lan" }));

  store = setActiveHubId(store, "dev-a");
  assert.equal(store.activeId, "dev-a");
  // Unknown host id leaves activeId untouched
  store = setActiveHubId(store, "missing-id");
  assert.equal(store.activeId, "dev-a");

  store = renameHubRecord(store, "dev-b", "  公司 GPU  ");
  assert.equal(store.hubs[1].alias, "公司 GPU");
  assert.equal(store.hubs[1].host, "linux-gpu.lan");

  // Clearing alias with blank string removes alias property
  store = renameHubRecord(store, "dev-b", "   ");
  assert.equal(store.hubs[1].alias, undefined);
  assert.equal("alias" in store.hubs[1], false);
});

test("removeHubRecord falls back to remaining host or empty when active host is removed", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "mac-a.local" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "mac-b.local" }));
  assert.equal(store.activeId, "dev-b");

  // Remove active Mac B -> falls back to Mac A
  store = removeHubRecord(store, "dev-b");
  assert.equal(store.hubs.length, 1);
  assert.equal(store.activeId, "dev-a");

  // Remove last Mac A -> empty store
  store = removeHubRecord(store, "dev-a");
  assert.deepEqual(store, { activeId: "", hubs: [] });

  // Saving empty store clears v1 too so legacy migration does not resurrect it
  backing.set("crossagents.mobile.pairing.v1", JSON.stringify(makeIroh()));
  saveHubStore(store);
  assert.equal(backing.has("crossagents.mobile.pairing.v1"), false);
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
});

test("cleanHostName strips .local and .lan suffixes and prefers trimmed alias", () => {
  assert.equal(cleanHostName("MacBook-Pro.local"), "MacBook-Pro");
  assert.equal(cleanHostName("dev-box.LAN."), "dev-box");
  assert.equal(cleanHostName("  server.local  ", "  工作室 Mac  "), "工作室 Mac");
  assert.equal(cleanHostName("server.local", "   "), "server");
  assert.equal(cleanHostName(""), "");
});

test("legacy savePairing and clearPairing wrappers operate over v2 store", () => {
  savePairing(makeIroh({ endpoint: "ep-1", deviceId: "dev-1", host: "one.local" }));
  savePairing(makeIroh({ endpoint: "ep-2", deviceId: "dev-2", host: "two.local" }));
  assert.equal(loadPairing()?.id, "dev-2");
  assert.equal(loadHubStore().hubs.length, 2);

  clearPairing();
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
  assert.equal(loadPairing(), null);
});
