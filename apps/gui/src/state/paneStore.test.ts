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
const { paneStore, browserScopeNow, registerWeb, removeWeb, updateWeb, webOwner, webUrl, setViewer, viewerOwnerNow } = await import("./paneStore.ts");

beforeEach(() => {
  storage.clear();
  resetHostScopeForTests(false);
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
});

test("paneStore isolates viewer, floating tab, and web tabs per host and purges removed hosts", () => {
  setViewer("agent-a1", browserScopeNow());
  registerWeb("web:tab-a", "https://a.example", { scope: browserScopeNow(), agentId: "agent-a1" }, "right");

  assert.equal(webUrl("web:tab-a"), "https://a.example");
  assert.equal(webOwner("web:tab-a"), "agent-a1");
  assert.equal(storage.has("crossagents.panes@host-a"), true);

  // Switch to host-b: host-a transient state and web tabs must not leak into host-b
  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  assert.equal(paneStore.getFloatTab(), null);
  assert.equal(paneStore.getView().peek, false);
  assert.equal(viewerOwnerNow(), null);
  assert.equal(webUrl("web:tab-a"), undefined);
  assert.equal(webOwner("web:tab-a"), undefined);

  registerWeb("web:tab-b", "https://b.example", { scope: browserScopeNow(), agentId: "agent-b1" }, "bottom");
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
  // This layout predates the mandatory, route-scoped team tab.
  storage.set("crossagents.panes@host-b", JSON.stringify({
    right: { tabs: ["task", "changes", "files", "graph", "web:tab-b", "web:missing", "web:unowned", "toString"], active: "task", open: true },
    bottom: { tabs: ["changes", "term:term-b", "background"], active: "changes", open: true },
    web: { "web:tab-b": { url: "https://b.example", owner: "agent-b" }, "web:unowned": { url: "https://unowned.example" } },
  }));
  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  assert.deepEqual(paneStore.getState().docks, {
    right: { tabs: ["team", "files", "graph", "web:tab-b"], active: null, open: true },
    bottom: { tabs: ["term:term-b", "background"], active: null, open: true },
  });
  assert.equal(webOwner("web:tab-b"), "agent-b");
  assert.equal(webUrl("web:tab-b"), "https://b.example");
  assert.equal(webUrl("web:missing"), undefined);
  assert.equal(webUrl("web:unowned"), undefined);
});


test("browser tabs close atomically and late navigation cannot restore their persisted entry", () => {
  const owner = { scope: browserScopeNow(), agentId: "A" };
  setViewer(owner.agentId, owner.scope);
  registerWeb("web:close-me", "https://a.example", owner, "right");
  const observed: ReturnType<typeof paneStore.getView>[] = [];
  const off = paneStore.subscribe(() => observed.push(paneStore.getView()));
  try {
    assert.equal(removeWeb("web:close-me", owner), true);
    updateWeb("web:close-me", "https://late.example", owner);
    assert.equal(removeWeb("web:close-me", owner), false);
    assert.equal(observed.length, 1);
    assert.equal(observed[0].state.web["web:close-me"], undefined);
    assert.ok(!observed[0].state.docks.right.tabs.includes("web:close-me"));
    assert.equal(observed[0].floatTab, null);
    const saved = JSON.parse(storage.get("crossagents.panes@host-a")!);
    assert.equal(saved.web["web:close-me"], undefined);
    assert.ok(!saved.right.tabs.includes("web:close-me"));
  } finally {
    off();
  }
});

test("background open and cross-conversation close leave the foreground tab selected", () => {
  const scope = browserScopeNow();
  const a = { scope, agentId: "A" };
  const b = { scope, agentId: "B" };
  setViewer(a.agentId, scope);
  registerWeb("web:tab-a", "https://a.example", a, "right");
  registerWeb("web:tab-b", "https://b.example", b, "right");
  assert.equal(paneStore.getState().docks.right.active, "web:tab-a");
  assert.equal(paneStore.getFloatTab(), "web:tab-a");
  assert.equal(removeWeb("web:tab-a", b), false);
  updateWeb("web:tab-a", "https://wrong.example", b);
  assert.equal(webUrl("web:tab-a"), "https://a.example");
  assert.equal(removeWeb("web:tab-b", b), true);
  assert.equal(paneStore.getState().docks.right.active, "web:tab-a");
});

test("a stale Hub activation cannot mutate a tab with the same persisted identity", () => {
  const old = { scope: browserScopeNow(), agentId: "A" };
  registerWeb("web:same", "https://a.example", old, "right");
  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  const other = { scope: browserScopeNow(), agentId: "A" };
  registerWeb("web:same", "https://b.example", other, "right");
  assert.equal(removeWeb("web:same", old), false);
  updateWeb("web:same", "https://wrong.example", old);
  assert.equal(webUrl("web:same"), "https://b.example");
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
  assert.equal(webUrl("web:same"), "https://a.example");
  assert.equal(removeWeb("web:same", old), false);
});
