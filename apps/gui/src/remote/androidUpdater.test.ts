import assert from "node:assert/strict";
import test from "node:test";
import { compareSemver, formatApkSize, parseNativeUpdateState } from "./androidUpdater.ts";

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
