import assert from "node:assert/strict";
import test from "node:test";
import { compareSemver, createAndroidUpdatesBridge, formatApkSize, parseNativeUpdateState } from "./androidUpdater.ts";

test("compareSemver orders stable and pre-release versions accurately", () => {
  assert.equal(compareSemver("0.3.29", "0.3.28"), 1);
  assert.equal(compareSemver("v0.3.29", "0.3.29"), 0);
  assert.equal(compareSemver("0.3.28", "0.3.29"), -1);
  assert.equal(compareSemver("0.4.0", "0.3.99"), 1);
  assert.equal(compareSemver("1.0.0", "0.9.9"), 1);
  assert.equal(compareSemver("0.3.29", "0.3.29-rc.1"), 1);
  assert.equal(compareSemver("0.3.29-alpha.10", "0.3.29-alpha.2"), 1);
  assert.equal(compareSemver("0.3.29-beta.1", "0.3.29-alpha.9"), 1);
  assert.equal(compareSemver("0.3.29-1", "0.3.29-alpha"), -1);
  assert.equal(compareSemver("0.3.29-alpha.1", "0.3.29-alpha"), 1);
});

test("formatApkSize produces clean human-readable sizes", () => {
  assert.equal(formatApkSize(undefined), "");
  assert.equal(formatApkSize(0), "");
  assert.equal(formatApkSize(512 * 1024), "512 KB");
  assert.equal(formatApkSize(18.5 * 1024 * 1024), "18.5 MB");
});

test("parseNativeUpdateState validates variants and clamps percentages", () => {
  assert.equal(parseNativeUpdateState("", "0.3.28"), null);
  assert.equal(parseNativeUpdateState("{bad json", "0.3.28"), null);
  assert.equal(parseNativeUpdateState('{"state":"unknown"}', "0.3.28"), null);

  assert.deepEqual(
    parseNativeUpdateState('{"state":"available","version":"0.3.29","size":19450000,"checked_at":"2026-11-28T05:00:00Z"}', "0.3.28"),
    {
      state: "available",
      current: "0.3.28",
      version: "0.3.29",
      size: 19450000,
      checked_at: "2026-11-28T05:00:00Z",
    },
  );

  assert.deepEqual(
    parseNativeUpdateState('{"state":"downloading","current":"0.3.28","version":"0.3.29","percent":140}', "0.3.28"),
    {
      state: "downloading",
      current: "0.3.28",
      version: "0.3.29",
      percent: 100,
    },
  );

  assert.deepEqual(
    parseNativeUpdateState('{"state":"ready","version":"0.3.29","permission_needed":true}', "0.3.28"),
    {
      state: "ready",
      current: "0.3.28",
      version: "0.3.29",
      permission_needed: true,
    },
  );
});

test("createAndroidUpdatesBridge.destroy() clears timers, visibilitychange listener, and global state callback", () => {
  const docAdded: Array<[string, unknown]> = [];
  const docRemoved: Array<[string, unknown]> = [];
  const clearedTimeouts: unknown[] = [];
  const clearedIntervals: unknown[] = [];
  const origDoc = Object.getOwnPropertyDescriptor(globalThis, "document");
  const origWin = Object.getOwnPropertyDescriptor(globalThis, "window");

  let nextTimerId = 1;
  const fakeWin: Record<string, unknown> = {
    CrossAgentsAndroidUpdater: {
      getStateJson: () => '{"state":"idle","current":"0.6.6"}',
      check: () => {},
      download: () => {},
      install: () => {},
    },
    setTimeout: () => nextTimerId++,
    clearTimeout: (id: unknown) => void clearedTimeouts.push(id),
    setInterval: () => nextTimerId++,
    clearInterval: (id: unknown) => void clearedIntervals.push(id),
  };
  Object.defineProperty(globalThis, "window", { configurable: true, value: fakeWin });
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: {
      visibilityState: "visible",
      addEventListener: (type: string, fn: unknown) => void docAdded.push([type, fn]),
      removeEventListener: (type: string, fn: unknown) => void docRemoved.push([type, fn]),
    },
  });
  try {
    const bridge = createAndroidUpdatesBridge();
    assert.ok(bridge);
    assert.equal(typeof fakeWin.__crossagentsAndroidUpdateState, "function");
    assert.equal(docAdded.length, 1);
    assert.equal(docAdded[0][0], "visibilitychange");

    bridge.destroy();
    assert.equal(fakeWin.__crossagentsAndroidUpdateState, undefined);
    assert.deepEqual(docRemoved, docAdded);
    assert.equal(clearedTimeouts.length >= 1, true);
    assert.equal(clearedIntervals.length, 1);
  } finally {
    if (origWin) Object.defineProperty(globalThis, "window", origWin);
    else Reflect.deleteProperty(globalThis, "window");
    if (origDoc) Object.defineProperty(globalThis, "document", origDoc);
    else Reflect.deleteProperty(globalThis, "document");
  }
});
