import assert from "node:assert/strict";
import { test } from "node:test";
import { HubCacheRegistry } from "./hubCache.ts";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

test("getOrCreate deduplicates shared loads and shares snapshots", async () => {
  const registry = new HubCacheRegistry();
  let calls = 0;
  const d = deferred<string[]>();
  const a = registry.ensure("agents", () => {
    calls++;
    return d.promise;
  });
  const b = registry.ensure("agents", () => {
    calls++;
    return Promise.resolve(["unused"]);
  });
  assert.equal(a, b);
  await Promise.resolve();
  assert.equal(calls, 1);
  d.resolve(["alice"]);
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(b.snapshot().data, ["alice"]);
});

test("invalidateAll retains cached data for instant paint and refreshes on ensure", async () => {
  const registry = new HubCacheRegistry({ defaultMaxAgeMs: 60_000 });
  let reads = 0;
  const c = registry.ensure("nodes", async () => [`n${++reads}`]);
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(c.snapshot().data, ["n1"]);

  registry.invalidateAll();
  assert.deepEqual(c.snapshot().data, ["n1"]);
  registry.ensure("nodes", async () => [`n${++reads}`]);
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 2);
  assert.deepEqual(c.snapshot().data, ["n2"]);
});

test("resetAll wipes data, keeps subscribed or pinned entries connected, and invokes onReset hooks", async () => {
  const registry = new HubCacheRegistry();
  let resets = 0;
  registry.onReset(() => { resets++; });

  const subCache = registry.ensure("devices", async () => ["d1"]);
  const unsub = subCache.subscribe(() => {});
  registry.ensure("pinnedKey", async () => ["p1"], { pinned: true });
  registry.ensure("ephemeral", async () => ["e1"]);
  await new Promise((done) => setImmediate(done));

  registry.resetAll();
  assert.equal(resets, 1);
  assert.equal(subCache.snapshot().data, undefined);
  assert.equal(subCache.snapshot().loading, true);
  assert.equal(registry.peek("ephemeral"), undefined);
  assert.ok(registry.peek("pinnedKey"));
  assert.equal(registry.peek("devices"), subCache);
  unsub();
});

test("scheduleRefresh coalesces burst events into one refresh", async () => {
  const registry = new HubCacheRegistry();
  let reads = 0;
  registry.ensure("agents", async () => {
    reads++;
    return [reads];
  });
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 1);

  registry.scheduleRefresh("agents", 10);
  registry.scheduleRefresh("agents", 10);
  registry.scheduleRefresh("agents", 10);
  await new Promise((done) => setTimeout(done, 35));
  assert.equal(reads, 2);
});

test("scheduleRefresh enforces maxWaitMs so rapid event bursts never starve refresh", async () => {
  const registry = new HubCacheRegistry();
  let reads = 0;
  registry.ensure("agents", async () => {
    reads++;
    return [reads];
  });
  await new Promise((done) => setImmediate(done));
  assert.equal(reads, 1);

  // Fire refreshes every 15ms for 90ms with debounce=30ms and maxWait=50ms:
  // without maxWait, debouncing would postpone refresh past 120ms; with maxWait=50ms it fires by ~50ms.
  for (let i = 0; i < 6; i++) {
    registry.scheduleRefresh("agents", 30, 50);
    await new Promise((done) => setTimeout(done, 15));
  }
  assert.ok(reads >= 2, `expected maxWait refresh during burst, got reads=${reads}`);
});

test("LRU eviction never drops subscribed or pinned entries", () => {
  const registry = new HubCacheRegistry({ maxEntries: 2 });
  const sub = registry.getOrCreate("sub", async () => 1);
  const unsub = sub.subscribe(() => {});
  registry.getOrCreate("pinned", async () => 2, { pinned: true });
  registry.getOrCreate("e1", async () => 3);
  registry.getOrCreate("e2", async () => 4);

  assert.ok(registry.peek("sub"));
  assert.ok(registry.peek("pinned"));
  assert.equal(registry.peek("e1"), undefined);
  assert.ok(registry.peek("e2"));
  unsub();
});
