import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { notifyHostScopeChange, resetHostScopeForTests } from "../lib/hostScope.ts";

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

const g = globalThis as Record<string, unknown>;
g.__BUILD__ ??= { dev: false, target: "desktop" };
g.__MOCK__ ??= false;

const storage = installMemoryStorage();
const { paneStore, rememberWeb, webOwner, webUrl, setViewer, viewerNow } = await import("./paneStore.ts");

beforeEach(() => {
  storage.clear();
  resetHostScopeForTests(false);
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
});

test("paneStore isolates viewer, floating tab, and web tabs per host and purges removed hosts", () => {
  paneStore.setFloatTab("web:tab-a");
  paneStore.setPeek(true);
  setViewer("agent-a1");
  rememberWeb("web:tab-a", "https://a.example", "agent-a1");

  assert.equal(webUrl("web:tab-a"), "https://a.example");
  assert.equal(webOwner("web:tab-a"), "agent-a1");
  assert.equal(storage.has("crossagents.panes@host-a"), true);

  // Switch to host-b: host-a transient state and web tabs must not leak into host-b
  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  assert.equal(paneStore.getFloatTab(), null);
  assert.equal(paneStore.getView().peek, false);
  assert.equal(viewerNow(), null);
  assert.equal(webUrl("web:tab-a"), undefined);
  assert.equal(webOwner("web:tab-a"), undefined);

  rememberWeb("web:tab-b", "https://b.example", "agent-b1");
  assert.equal(webUrl("web:tab-b"), "https://b.example");
  assert.equal(storage.has("crossagents.panes@host-b"), true);

  // Switch back to host-a: host-a's persisted web tab restores, host-b's stays isolated
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
  assert.equal(webUrl("web:tab-a"), "https://a.example");
  assert.equal(webUrl("web:tab-b"), undefined);

  // Remove host-b: host-b's scoped storage is purged
  notifyHostScopeChange("host-a", ["host-a"]);
  assert.equal(storage.has("crossagents.panes@host-b"), false);
  assert.equal(storage.has("crossagents.panes@host-a"), true);
});

test("restoring a dock drops removed task and changes panes but keeps current tools and owned browser tabs", () => {
  storage.setItem("crossagents.panes@host-b", JSON.stringify({
    right: { tabs: ["task", "changes", "files", "graph", "web:tab-b", "toString"], active: "task", open: true },
    bottom: { tabs: ["changes", "term:term-b", "background"], active: "changes", open: true },
    web: { "web:tab-b": { url: "https://b.example", owner: "agent-b" } },
  }));
  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  assert.deepEqual(paneStore.getState().docks, {
    right: { tabs: ["files", "graph", "web:tab-b"], active: null, open: true },
    bottom: { tabs: ["term:term-b", "background"], active: null, open: true },
  });
  assert.equal(webOwner("web:tab-b"), "agent-b");
});
