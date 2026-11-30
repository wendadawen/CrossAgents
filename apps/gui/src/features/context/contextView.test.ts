import assert from "node:assert/strict";
import test from "node:test";
import { contextMeter, hasContextUsage, NO_WINDOW_NOTE } from "./contextView.ts";

test("a known window draws the ring with a percentage", () => {
  const m = contextMeter({ used: 76_000, size: 200_000 });
  assert.equal(m?.kind, "ring");
  assert.equal(m?.text, "上下文 38%");
  assert.equal(m?.title, "76k / 200k tokens");
});

test("an unknown window shows the used tokens and says why", () => {
  const m = contextMeter({ used: 76_000, size: 0 });
  assert.equal(m?.kind, "count");
  assert.equal(m?.text, "上下文 76k");
  assert.equal(m?.kind === "count" && m.count, "76k");
  assert.ok(m?.title.includes(NO_WINDOW_NOTE));
});

test("no usage is no meter", () => {
  assert.equal(contextMeter(null), undefined);
  assert.equal(contextMeter({ used: 0, size: 0 }), undefined);
});

test("the popup has usage with a window or with tokens alone", () => {
  assert.equal(hasContextUsage({ used: 5, size: 0 }), true);
  assert.equal(hasContextUsage({ used: 0, size: 100 }), true);
  assert.equal(hasContextUsage({ used: 0, size: 0 }), false);
  assert.equal(hasContextUsage(null), false);
});
