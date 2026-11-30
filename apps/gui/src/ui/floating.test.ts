import assert from "node:assert/strict";
import { test } from "node:test";
import { placeFloating } from "./floating.ts";

const viewport = { width: 400, height: 600 };
const size = { width: 200, height: 100 };

test("below the anchor, left edges lined up", () => {
  const p = placeFloating({ top: 100, left: 50, width: 32, height: 32 }, size, viewport);
  assert.deepEqual(p, { top: 136, left: 50, side: "below" });
});

test("align end lines the right edges up", () => {
  const p = placeFloating({ top: 100, left: 300, width: 32, height: 32 }, size, viewport, { align: "end" });
  assert.equal(p.left, 132);
});

test("flips above when there is no room below", () => {
  const p = placeFloating({ top: 560, left: 50, width: 32, height: 32 }, size, viewport);
  assert.equal(p.side, "above");
  assert.equal(p.top, 456);
});

test("clamped inside the viewport at the edges", () => {
  const p = placeFloating({ top: 100, left: 380, width: 32, height: 32 }, size, viewport);
  assert.equal(p.left, 192);
  const q = placeFloating({ top: 100, left: -20, width: 32, height: 32 }, size, viewport, { align: "end" });
  assert.equal(q.left, 8);
});
