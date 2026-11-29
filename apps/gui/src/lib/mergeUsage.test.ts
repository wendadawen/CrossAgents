import assert from "node:assert/strict";
import { test } from "node:test";
import { mergeUsage } from "./mergeUsage.ts";

const usage = (used: number, size: number) => ({ used, size, cost_usd: null, tokens: undefined });

test("a report without the window keeps the one already known", () => {
  const merged = mergeUsage(usage(10_000, 200_000), { used: 50_000, size: 0, cost_usd: 0.5 });
  assert.deepEqual([merged.used, merged.size, merged.cost_usd], [50_000, 200_000, 0.5]);
});

test("a report with neither figure only moves tokens and cost", () => {
  const tokens = { input: 1, cached_input: 0, cache_write_input: 0, output: 2, reasoning_output: 0, total: 3, requests: null };
  const merged = mergeUsage(usage(50_000, 200_000), { used: 0, size: 0, cost_usd: 0.7, tokens });
  assert.deepEqual([merged.used, merged.size, merged.cost_usd], [50_000, 200_000, 0.7]);
  assert.deepEqual(merged.tokens, tokens);
});

test("a window that is said wins; the breakdown is kept until the next one", () => {
  const parts = [{ kind: "system", tokens: 10 }] as never;
  const merged = mergeUsage({ ...usage(50_000, 200_000), parts }, { used: 60_000, size: 1_000_000, cost_usd: null });
  assert.deepEqual([merged.used, merged.size], [60_000, 1_000_000]);
  assert.equal(merged.parts, parts);
  assert.deepEqual([mergeUsage(null, usage(5_000, 0)).used, mergeUsage(undefined, usage(5_000, 0)).size], [5_000, 0]);
});
