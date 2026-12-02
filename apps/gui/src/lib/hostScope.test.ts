import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { forget, keyOf, read, write } from "./draft.ts";
import { currentState, noteHub } from "./features.ts";
import {
  adoptUnscoped,
  getActiveHostScopeId,
  notifyHostScopeChange,
  registerHostScoped,
  resetHostScopeForTests,
  scopedStorageKey,
} from "./hostScope.ts";
import { HostSnapshotPark } from "./hosts.ts";
import { storedSet } from "./pins.ts";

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

let storageMap: Map<string, string>;

beforeEach(() => {
  storageMap = installMemoryStorage();
  resetHostScopeForTests();
});

test("scopedStorageKey scopes every host id uniformly without collision", () => {
  assert.equal(getActiveHostScopeId(), "");
  assert.equal(scopedStorageKey("crossagents.workspace"), "crossagents.workspace");
  assert.equal(scopedStorageKey("crossagents.workspace", ""), "crossagents.workspace");
  assert.equal(scopedStorageKey("crossagents.workspace", "mac-a"), "crossagents.workspace@mac-a");
  assert.equal(scopedStorageKey("crossagents.workspace", "mac-b"), "crossagents.workspace@mac-b");

  notifyHostScopeChange("mac-a", ["mac-a", "mac-b"]);
  assert.equal(getActiveHostScopeId(), "mac-a");
  assert.equal(scopedStorageKey("crossagents.unread"), "crossagents.unread@mac-a");
  assert.notEqual(
    scopedStorageKey("crossagents.unread", "mac-a"),
    scopedStorageKey("crossagents.unread", "mac-b"),
  );
});

test("notifyHostScopeChange fires onSwitch and onRemoved with activeHostId updated before callbacks", () => {
  const events: string[] = [];
  const off = registerHostScoped({
    onSwitch(prev, next) {
      events.push(`switch:${prev ?? "none"}->${next}:active=${getActiveHostScopeId()}`);
    },
    onRemoved(hostId) {
      events.push(`removed:${hostId}:active=${getActiveHostScopeId()}`);
    },
  });

  try {
    // Initial host activation fires onSwitch(undefined, hostA)
    notifyHostScopeChange("mac-a", ["mac-a", "mac-b"]);
    assert.deepEqual(events, ["switch:none->mac-a:active=mac-a"]);

    // Switch mac-a -> mac-b
    notifyHostScopeChange("mac-b", ["mac-a", "mac-b"]);
    assert.deepEqual(events, [
      "switch:none->mac-a:active=mac-a",
      "switch:mac-a->mac-b:active=mac-b",
    ]);

    // Revoke mac-b and fall back to mac-a
    notifyHostScopeChange("mac-a", ["mac-a"]);
    assert.deepEqual(events, [
      "switch:none->mac-a:active=mac-a",
      "switch:mac-a->mac-b:active=mac-b",
      "removed:mac-b:active=mac-a",
      "switch:mac-b->mac-a:active=mac-a",
    ]);

    // No-op repeat does nothing
    notifyHostScopeChange("mac-a", ["mac-a"]);
    assert.equal(events.length, 4);

    // Background host removed without switching active
    notifyHostScopeChange("mac-a", ["mac-a", "mac-c"]);
    notifyHostScopeChange("mac-a", ["mac-a"]);
    assert.deepEqual(events.slice(4), ["removed:mac-c:active=mac-a"]);
  } finally {
    off();
  }
});

test("mobile cold boot directly onto a remote host triggers onSwitch so scoped stores reload", () => {
  const switched: Array<[string | undefined, string]> = [];
  const removed: string[] = [];
  const off = registerHostScoped({
    onSwitch(prev, next) {
      switched.push([prev, next]);
    },
    onRemoved(id) {
      removed.push(id);
    },
  });
  try {
    notifyHostScopeChange("mac-a", ["mac-a"]);
    assert.deepEqual(removed, []);
    assert.deepEqual(switched, [[undefined, "mac-a"]]);

    notifyHostScopeChange("unpaired", []);
    assert.deepEqual(removed, ["mac-a"]);
    assert.deepEqual(switched, [
      [undefined, "mac-a"],
      ["mac-a", "unpaired"],
    ]);
  } finally {
    off();
  }
});

test("draft, pins, and features stay completely isolated per host and purge removed hosts", () => {
  const pinStore = storedSet("crossagents.testPins");

  // Mac A writes draft + pin + hub features
  notifyHostScopeChange("mac-a", ["mac-a", "mac-b"]);
  assert.equal(keyOf({ kind: "home" }), "crossagents.draft.home@mac-a");
  write({ kind: "home" }, { text: "Mac A draft", title: "", held: [] });
  pinStore.toggle("s:agent-a");
  noteHub(["devices", "work"]);
  assert.equal(currentState().known, true);
  assert.equal(read({ kind: "home" })?.text, "Mac A draft");
  assert.equal(storageMap.get("crossagents.testPins@mac-a"), JSON.stringify(["s:agent-a"]));

  // Switch to Mac B -> clean slate, Mac A data never leaks
  notifyHostScopeChange("mac-b", ["mac-a", "mac-b"]);
  assert.equal(currentState().known, false);
  assert.equal(read({ kind: "home" }), undefined);
  write({ kind: "home" }, { text: "Mac B draft", title: "", held: [] });
  pinStore.toggle("s:agent-b");
  assert.equal(storageMap.get("crossagents.testPins@mac-b"), JSON.stringify(["s:agent-b"]));

  // Revoke Mac A -> Mac A's storage keys are purged, Mac B remains intact
  notifyHostScopeChange("mac-b", ["mac-b"]);
  assert.equal(storageMap.has("crossagents.draft.home@mac-a"), false);
  assert.equal(storageMap.has("crossagents.testPins@mac-a"), false);
  assert.equal(read({ kind: "home" })?.text, "Mac B draft");
  assert.equal(storageMap.get("crossagents.testPins@mac-b"), JSON.stringify(["s:agent-b"]));

  forget({ kind: "home" });
});

test("HostSnapshotPark never re-parks removed hosts or unpaired identity", () => {
  const park = new HostSnapshotPark();
  park.currentHostId = "mac-a";
  park.save("mac-a", { resources: new Map([["agents", ["a1"]]]), seq: 5 });

  // Simulate revoking mac-a while transitioning to mac-b (validIds excludes mac-a)
  const validIds = ["mac-b"];
  const prev = park.currentHostId;
  park.currentHostId = "mac-b";
  if (prev !== "unpaired" && validIds.includes(prev)) {
    park.save(prev, { resources: new Map(), seq: 6 });
  } else {
    park.delete(prev);
  }
  park.prune(validIds);

  assert.equal(park.get("mac-a"), undefined);
  park.save("unpaired", { resources: new Map([["agents", ["stale"]]]), seq: 1 });
  assert.equal(park.get("unpaired"), undefined);
});

test("adoptUnscoped moves only work from before the first identity to that host", () => {
  const items = [
    { key: 1, hostId: "" },
    { key: 2, hostId: "host-a" },
  ];
  assert.deepEqual(adoptUnscoped(items, "host-b"), [
    { key: 1, hostId: "host-b" },
    { key: 2, hostId: "host-a" },
  ]);
  assert.equal(items[0]?.hostId, "");
});
