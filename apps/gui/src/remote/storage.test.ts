import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import {
  cleanHostName,
  loadHubStore,
  removeHubRecord,
  saveHubStore,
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

test("loadHubStore returns empty store when nothing is persisted or JSON is corrupt", () => {
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
  backing.set("crossagents.mobile.hubs.v2", "{not valid json");
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
});

test("saveHubStore and loadHubStore round-trip v2 multi-hub store cleanly and strip legacy alias", () => {
  let store = upsertHubRecord(loadHubStore(), makeIroh({ hubId: "hub-uuid-a" }));
  saveHubStore(store);

  const loaded = loadHubStore();
  assert.equal(loaded.activeId, "dev-a");
  assert.equal(loaded.hubs.length, 1);
  assert.equal(loaded.hubs[0].id, "dev-a");
  assert.equal(loaded.hubs[0].hubId, "hub-uuid-a");
  assert.equal(loaded.hubs[0].host, "mac-a.local");
  assert.equal("alias" in loaded.hubs[0], false);

  const rawV2 = backing.get("crossagents.mobile.hubs.v2");
  assert.ok(rawV2);
  assert.deepEqual(JSON.parse(rawV2), loaded);
});

test("upsertHubRecord adds Mac A and Mac B without overwriting either", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "Mac-A.local", hubId: "hub-a" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "Mac-B.local", hubId: "hub-b" }));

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

test("upsertHubRecord deduplicates canonically by hubId across direct and iroh routes, plus endpoint/deviceId", () => {
  let store = loadHubStore();
  store = upsertHubRecord(
    store,
    makeDirect({ baseUrl: "https://mac-a.example.com", host: "Mac-A.local", hubId: "hub-same" }),
  );
  assert.equal(store.hubs.length, 1);

  // Pairing the same Hub over iroh with the same hubId updates in-place (zero duplicates)
  store = upsertHubRecord(
    store,
    makeIroh({ endpoint: "ep-a", deviceId: "dev-a2", token: "cad_new", host: "MacBook-Pro.local", hubId: "hub-same" }),
  );
  assert.equal(store.hubs.length, 1);
  assert.equal(store.hubs[0].mode, "iroh");
  assert.equal(store.hubs[0].hubId, "hub-same");
  assert.equal(store.hubs[0].deviceId, "dev-a2");
  assert.equal(store.hubs[0].token, "cad_new");

  // Updating by deviceId when endpoint is omitted also deduplicates and preserves hubId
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
  assert.equal(store.hubs[0].hubId, "hub-same");
  assert.equal(store.hubs[0].token, "cad_new_2");
});

test("setActiveHubId switches active host and ignores unknown ids", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "mac-a.local" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "linux-gpu.lan" }));

  store = setActiveHubId(store, "dev-a");
  assert.equal(store.activeId, "dev-a");
  store = setActiveHubId(store, "missing-id");
  assert.equal(store.activeId, "dev-a");
});

test("removeHubRecord falls back to remaining host or empty when active host is removed", () => {
  let store = loadHubStore();
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-a", deviceId: "dev-a", host: "mac-a.local" }));
  store = upsertHubRecord(store, makeIroh({ endpoint: "ep-b", deviceId: "dev-b", host: "mac-b.local" }));
  assert.equal(store.activeId, "dev-b");

  store = removeHubRecord(store, "dev-b");
  assert.equal(store.hubs.length, 1);
  assert.equal(store.activeId, "dev-a");

  store = removeHubRecord(store, "dev-a");
  assert.deepEqual(store, { activeId: "", hubs: [] });
  saveHubStore(store);
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
});

test("cleanHostName strips .local and .lan suffixes canonically without alias", () => {
  assert.equal(cleanHostName("MacBook-Pro.local"), "MacBook-Pro");
  assert.equal(cleanHostName("dev-box.LAN."), "dev-box");
  assert.equal(cleanHostName("  工作室 Mac.local  "), "工作室 Mac");
  assert.equal(cleanHostName(""), "");
});
