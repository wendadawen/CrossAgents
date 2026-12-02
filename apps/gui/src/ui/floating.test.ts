import assert from "node:assert/strict";
import { test } from "node:test";
import { computePopoverPosition, getVisualViewportBox, placeFloating } from "./floating.ts";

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

test("clamps tooltip horizontally inside 360px mobile viewport on right-edge trigger", () => {
  const pos = computePopoverPosition({
    anchor: { left: 332, top: 180, width: 16, height: 16 },
    bubble: { width: 240, height: 56 },
    viewport: { width: 360, height: 780 },
  });
  assert.equal(pos.placement, "bottom");
  assert.equal(pos.left + 240 <= 360 - 12, true);
  assert.equal(pos.left >= 12, true);
  assert.equal(pos.arrowLeft <= 228, true);
});

test("clamps tooltip horizontally on left-edge trigger in 320px viewport", () => {
  const pos = computePopoverPosition({
    anchor: { left: 4, top: 90, width: 16, height: 16 },
    bubble: { width: 240, height: 52 },
    viewport: { width: 320, height: 640 },
  });
  assert.equal(pos.left, 12);
  assert.equal(pos.maxWidth, 280);
  assert.equal(pos.arrowLeft, 12);
});

test("flips tooltip above anchor when bottom overflows viewport", () => {
  const pos = computePopoverPosition({
    anchor: { left: 170, top: 680, width: 16, height: 16 },
    bubble: { width: 200, height: 72 },
    viewport: { width: 360, height: 740 },
  });
  assert.equal(pos.placement, "top");
  assert.equal(pos.top, 680 - 8 - 72);
});

test("clamps maxWidth dynamically for very narrow viewports", () => {
  const pos = computePopoverPosition({
    anchor: { left: 100, top: 100, width: 16, height: 16 },
    bubble: { width: 260, height: 60 },
    viewport: { width: 240, height: 480 },
  });
  assert.equal(pos.maxWidth, 216);
  assert.equal(pos.left >= 12, true);
});

test("centers cleanly on wide desktop viewport", () => {
  const pos = computePopoverPosition({
    anchor: { left: 712, top: 200, width: 16, height: 16 },
    bubble: { width: 220, height: 48 },
    viewport: { width: 1440, height: 900 },
  });
  assert.equal(pos.placement, "bottom");
  assert.equal(pos.left, 720 - 110);
  assert.equal(pos.top, 224);
  assert.equal(pos.arrowLeft, 110);
});

test("clamps maxHeight and respects visualViewport offsets when keyboard shrinks space", () => {
  const pos = computePopoverPosition({
    anchor: { left: 180, top: 120, width: 16, height: 16 },
    bubble: { width: 220, height: 300 },
    viewport: { width: 390, height: 320, offsetLeft: 0, offsetTop: 10 },
  });
  assert.equal(pos.placement, "bottom");
  assert.equal(pos.top, 144);
  assert.equal(pos.maxHeight, 174);
});
