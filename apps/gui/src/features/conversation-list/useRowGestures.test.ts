import assert from "node:assert/strict";
import { test } from "node:test";
import { createClickSuppressor, endOfPress } from "./useRowGestures.ts";

test("a lifted drag drops and swallows the click", () => {
  assert.deepEqual(endOfPress({ dragging: true, armed: true }, "up"), { drop: true, swallowClick: true });
});
test("a lifted long press only swallows the click", () => {
  assert.deepEqual(endOfPress({ dragging: false, armed: true }, "up"), { drop: false, swallowClick: true });
});
test("a plain tap does nothing special", () => {
  assert.deepEqual(endOfPress({ dragging: false, armed: false }, "up"), { drop: false, swallowClick: false });
});
test("a cancelled drag never drops", () => {
  assert.deepEqual(endOfPress({ dragging: true, armed: true }, "cancel"), { drop: false, swallowClick: false });
});

test("createClickSuppressor consumes immediate synthetic click and self-clears if no click fires", async () => {
  const guard = createClickSuppressor();
  assert.equal(guard.consume(), false);

  guard.arm();
  assert.equal(guard.isSuppressed(), true);
  assert.equal(guard.consume(), true);
  assert.equal(guard.consume(), false);

  guard.arm();
  assert.equal(guard.isSuppressed(), true);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(guard.isSuppressed(), false);
  assert.equal(guard.consume(), false);
});
