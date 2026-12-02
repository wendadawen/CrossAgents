import assert from "node:assert/strict";
import { test } from "node:test";
import { autoFocusAllowed, readInputMode } from "./input.ts";

test("readInputMode maps (pointer: coarse) to touch", () => {
  assert.equal(readInputMode(() => ({ matches: true })), "touch");
  assert.equal(readInputMode(() => ({ matches: false })), "pointer");
  assert.equal(readInputMode(() => undefined), "pointer");
  assert.equal(readInputMode(), "pointer");
  assert.equal(
    readInputMode(() => {
      throw new Error("unsupported");
    }),
    "pointer",
  );
});

test("autoFocusAllowed suppresses autoFocus on touch devices", () => {
  assert.equal(autoFocusAllowed(true, "pointer"), true);
  assert.equal(autoFocusAllowed(true, "touch"), false);
  assert.equal(autoFocusAllowed(false, "pointer"), false);
  assert.equal(autoFocusAllowed(false, "touch"), false);
  assert.equal(autoFocusAllowed(), true);
});
