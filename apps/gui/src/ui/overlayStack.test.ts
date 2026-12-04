import assert from "node:assert/strict";
import { test } from "node:test";
import { clearBackHandlers, dismissTopOverlay, isTopBackHandler, registerBackHandler } from "../lib/backStack.ts";
import { wrapFocusIndex } from "./overlayStack.ts";

test("modal focus wraps in both directions and starts at a usable edge", () => {
  assert.equal(wrapFocusIndex(2, 3, false), 0);
  assert.equal(wrapFocusIndex(0, 3, true), 2);
  assert.equal(wrapFocusIndex(-1, 3, false), 0);
  assert.equal(wrapFocusIndex(-1, 3, true), 2);
  assert.equal(wrapFocusIndex(1, 3, false), 2);
  assert.equal(wrapFocusIndex(1, 3, true), 0);
  assert.equal(wrapFocusIndex(-1, 0, false), -1);
});


test("overlay identity follows the existing Back stack and removal exposes exactly one parent", () => {
  clearBackHandlers();
  const calls: string[] = [];
  const closeParent = () => { calls.push("parent"); };
  const closeChild = () => { calls.push("child"); };
  const removeParent = registerBackHandler(closeParent);
  const removeChild = registerBackHandler(closeChild);
  try {
    assert.equal(isTopBackHandler(closeParent), false);
    assert.equal(isTopBackHandler(closeChild), true);
    assert.equal(dismissTopOverlay(), true);
    assert.deepEqual(calls, ["child"]);
    removeChild();
    assert.equal(isTopBackHandler(closeParent), true);
    assert.equal(dismissTopOverlay(), true);
    assert.deepEqual(calls, ["child", "parent"]);
  } finally {
    removeChild();
    removeParent();
  }
});
