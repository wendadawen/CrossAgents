import assert from "node:assert/strict";
import { test } from "node:test";
import { computePopoverPosition } from "./popoverPosition.ts";

test("clamps tooltip horizontally inside 360px mobile viewport on right-edge trigger", () => {
  const pos = computePopoverPosition({
    anchor: { left: 332, top: 180, right: 348, bottom: 196, width: 16, height: 16 },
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
    anchor: { left: 4, top: 90, right: 20, bottom: 106, width: 16, height: 16 },
    bubble: { width: 240, height: 52 },
    viewport: { width: 320, height: 640 },
  });
  assert.equal(pos.left, 12);
  assert.equal(pos.maxWidth, 280);
  assert.equal(pos.arrowLeft, 12);
});

test("flips tooltip above anchor when bottom overflows viewport", () => {
  const pos = computePopoverPosition({
    anchor: { left: 170, top: 680, right: 186, bottom: 696, width: 16, height: 16 },
    bubble: { width: 200, height: 72 },
    viewport: { width: 360, height: 740 },
  });
  assert.equal(pos.placement, "top");
  assert.equal(pos.top, 680 - 8 - 72);
});

test("clamps maxWidth dynamically for very narrow viewports", () => {
  const pos = computePopoverPosition({
    anchor: { left: 100, top: 100, right: 116, bottom: 116, width: 16, height: 16 },
    bubble: { width: 260, height: 60 },
    viewport: { width: 240, height: 480 },
  });
  assert.equal(pos.maxWidth, 216);
  assert.equal(pos.left >= 12, true);
});

test("centers cleanly on wide desktop viewport", () => {
  const pos = computePopoverPosition({
    anchor: { left: 712, top: 200, right: 728, bottom: 216, width: 16, height: 16 },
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
    anchor: { left: 180, top: 120, right: 196, bottom: 136, width: 16, height: 16 },
    bubble: { width: 220, height: 300 },
    viewport: { width: 390, height: 320, offsetLeft: 0, offsetTop: 10 },
  });
  assert.equal(pos.placement, "bottom");
  assert.equal(pos.top, 144);
  assert.equal(pos.maxHeight, 174);
});
