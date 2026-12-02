import assert from "node:assert/strict";
import { test } from "node:test";
import { getVisualViewportBox, placeFloating } from "./floating.ts";

const viewport = { width: 400, height: 600 };
const size = { width: 200, height: 100 };

test("below the anchor, left edges lined up", () => {
  const p = placeFloating({ top: 100, left: 50, width: 32, height: 32 }, size, viewport);
  assert.deepEqual(p, { top: 136, left: 50, maxWidth: 384, maxHeight: 456, side: "below" });
});

test("align end lines the right edges up", () => {
  const p = placeFloating({ top: 100, left: 300, width: 32, height: 32 }, size, viewport, { align: "end" });
  assert.equal(p.left, 132);
});

test("flips above when there is no room below", () => {
  const p = placeFloating({ top: 560, left: 50, width: 32, height: 32 }, size, viewport);
  assert.equal(p.side, "above");
  assert.equal(p.top, 456);
  assert.equal(p.maxHeight, 548);
});

test("clamped inside the viewport at the edges", () => {
  const p = placeFloating({ top: 100, left: 380, width: 32, height: 32 }, size, viewport);
  assert.equal(p.left, 192);
  const q = placeFloating({ top: 100, left: -20, width: 32, height: 32 }, size, viewport, { align: "end" });
  assert.equal(q.left, 8);
});

test("clamps oversized floating layers and respects visualViewport offsets", () => {
  const p = placeFloating(
    { top: 120, left: 300, width: 40, height: 30 },
    { width: 500, height: 400 },
    { width: 390, height: 320, offsetLeft: 10, offsetTop: 20 },
    { align: "end" },
  );
  assert.equal(p.maxWidth, 374);
  assert.equal(p.left, 18);
  assert.equal(p.side, "below");
  assert.equal(p.top, 154);
  assert.equal(p.maxHeight, 178);
});

test("getVisualViewportBox falls back cleanly without reading window.innerHeight", () => {
  assert.deepEqual(getVisualViewportBox(), { width: 1440, height: 900, offsetLeft: 0, offsetTop: 0 });
});
