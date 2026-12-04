import assert from "node:assert/strict";
import { test } from "node:test";
import { ResourceCache } from "./resourceCache.ts";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

test("cold mounts share one read and returning pages keep the available list", async () => {
  const read = deferred<string[]>();
  let calls = 0;
  const cache = new ResourceCache(() => { calls++; return read.promise; });
  cache.ensure(); cache.ensure(); cache.ensure();
  await Promise.resolve();
  assert.equal(calls, 1);
  read.resolve(["fast-model"]);
  await new Promise((done) => setImmediate(done));
  cache.ensure();
  assert.equal(calls, 1);
  assert.deepEqual(cache.snapshot().data, ["fast-model"]);
});

test("refresh bursts make one follow-up and never blank a usable list", async () => {
  const reads = [deferred<string[]>(), deferred<string[]>()];
  let calls = 0;
  const cache = new ResourceCache(() => reads[calls++].promise);
  const first = cache.refresh();
  for (let i = 0; i < 20; i++) void cache.refresh();
  reads[0].resolve(["old"]);
  await first;
  await Promise.resolve();
  assert.equal(calls, 2);
  assert.deepEqual(cache.snapshot().data, ["old"]);
  reads[1].resolve(["visible-after-change"]);
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(cache.snapshot().data, ["visible-after-change"]);
});

test("hub switches and reconnects discard both old data and late responses", async () => {
  const reads = [deferred<string[]>(), deferred<string[]>()];
  let calls = 0;
  const cache = new ResourceCache(() => reads[calls++].promise);
  const old = cache.refresh();
  await Promise.resolve();
  cache.reset();
  const fresh = cache.refresh();
  reads[0].resolve(["hub-A-private"]);
  await old;
  assert.equal(cache.snapshot().data, undefined);
  reads[1].resolve(["hub-B"]);
  await fresh;
  assert.deepEqual(cache.snapshot().data, ["hub-B"]);
});

test("failed refresh preserves available models and can recover", async () => {
  let fail = false;
  const cache = new ResourceCache(async () => {
    if (fail) throw new Error("offline");
    return ["available"];
  });
  await cache.refresh();
  fail = true;
  await cache.refresh();
  assert.deepEqual(cache.snapshot().data, ["available"]);
  assert.match(cache.snapshot().error!, /offline/);
  fail = false;
  await cache.refresh();
  assert.equal(cache.snapshot().error, undefined);
});

test("returning to an expired catalog revalidates while retaining usable models", async () => {
  let reads = 0;
  const fresh = deferred<string[]>();
  const cache = new ResourceCache(() => ++reads === 1 ? Promise.resolve(["kept"]) : fresh.promise, 0);
  await cache.refresh();
  cache.ensure(); cache.ensure();
  await Promise.resolve();
  assert.equal(reads, 2);
  assert.deepEqual(cache.snapshot().data, ["kept"]);
  fresh.resolve(["updated"]);
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(cache.snapshot().data, ["updated"]);
});

test("invalidate keeps rendered data while forcing background revalidation on next ensure", async () => {
  let reads = 0;
  const inflight = deferred<string[]>();
  const nextRead = deferred<string[]>();
  const cache = new ResourceCache(() => {
    reads++;
    return reads === 1 ? Promise.resolve(["initial"]) : reads === 2 ? inflight.promise : nextRead.promise;
  }, 60_000);
  await cache.refresh();
  assert.deepEqual(cache.snapshot().data, ["initial"]);

  // Start a read right before disconnect, then invalidate on disconnect.
  const dropped = cache.refresh();
  await Promise.resolve();
  cache.invalidate();
  inflight.resolve(["stale-pre-disconnect"]);
  await dropped;

  // Data stays visible without blanking, and stale in-flight payload was discarded.
  assert.deepEqual(cache.snapshot().data, ["initial"]);

  // Reconnect triggers revalidation even though maxAgeMs = 60s.
  cache.ensure();
  await Promise.resolve();
  assert.equal(reads, 3);
  nextRead.resolve(["fresh-after-reconnect"]);
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(cache.snapshot().data, ["fresh-after-reconnect"]);
});

test("seed populates initial data synchronously and skips cold read while fresh", async () => {
  let reads = 0;
  const cache = new ResourceCache(async () => {
    reads++;
    return ["fetched"];
  }, 60_000);
  cache.seed(["seeded"]);
  assert.deepEqual(cache.snapshot(), { data: ["seeded"], loading: false });
  cache.ensure();
  await Promise.resolve();
  assert.equal(reads, 0);
});

test("patch updates cached data in place without resetting loading state", () => {
  const cache = new ResourceCache<string[]>(async () => []);
  cache.seed(["a", "b"]);
  let emits = 0;
  const unsub = cache.subscribe(() => { emits++; });

  cache.patch((list) => (list ? [...list, "c"] : undefined));
  assert.deepEqual(cache.snapshot(), { data: ["a", "b", "c"], loading: false });
  assert.equal(emits, 1);

  // Returning undefined or same reference does not trigger redundant re-renders.
  cache.patch(() => undefined);
  cache.patch((list) => list);
  assert.equal(emits, 1);
  unsub();
});

test("refresh merges against the cache at commit time, preserving newer SSE activity", async () => {
  const read = deferred<{ activity: number; title: string }>();
  const cache = new ResourceCache(() => read.promise);
  cache.setRefreshMerge((current, incoming) => ({ ...incoming, activity: Math.max(current?.activity ?? 0, incoming.activity) }));
  cache.seed({ activity: 1, title: "old" });
  const refreshed = cache.refresh();
  await Promise.resolve();
  read.resolve({ activity: 2, title: "new title" });
  cache.patch(() => ({ activity: 3, title: "old" }));
  await refreshed;
  assert.deepEqual(cache.snapshot().data, { activity: 3, title: "new title" });
  cache.reset();
  await cache.refresh();
  assert.deepEqual(cache.snapshot().data, { activity: 2, title: "new title" });
});
