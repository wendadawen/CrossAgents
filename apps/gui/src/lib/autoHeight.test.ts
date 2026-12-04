import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { fitHeight } from "./autoHeight.ts";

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
