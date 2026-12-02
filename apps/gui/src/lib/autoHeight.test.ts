import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { atBottom, fitHeight, keepScroll } from "./autoHeight.ts";

describe("fitHeight", () => {
  it("is null when the height already fits", () => {
    assert.equal(fitHeight(40, 40, 240), null);
    assert.equal(fitHeight(39.4, 40, 240), null);
  });
  it("grows and shrinks, capped at max", () => {
    assert.equal(fitHeight(80, 40, 240), 80);
    assert.equal(fitHeight(20, 40, 240), 20);
    assert.equal(fitHeight(900, 40, 240), 240);
    assert.equal(fitHeight(900, 240, 240), null);
  });
});

describe("keepScroll", () => {
  it("stays at the bottom", () => {
    const before = { top: 1000, height: 1600, client: 600 };
    assert.equal(atBottom(before), true);
    assert.equal(keepScroll(before, { height: 1600, client: 560 }), 1040);
  });
  it("keeps the top line when scrolled up", () => {
    const before = { top: 400, height: 1600, client: 600 };
    assert.equal(keepScroll(before, { height: 1600, client: 560 }), 400);
  });
});
