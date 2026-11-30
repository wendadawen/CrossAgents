import assert from "node:assert/strict";
import { test } from "node:test";
import { BP_NARROW, BP_OVERLAY_PANEL } from "./breakpoints.ts";

test("the two layout breakpoints are 720 and 1180", () => {
  assert.equal(BP_NARROW, 720);
  assert.equal(BP_OVERLAY_PANEL, 1180);
});
