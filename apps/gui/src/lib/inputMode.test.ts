import assert from "node:assert/strict";
import { test } from "node:test";
import { isCoarsePointer } from "./inputMode.ts";

test("isCoarsePointer reads pointer media query safely", () => {
  assert.equal(isCoarsePointer(() => ({ matches: true })), true);
  assert.equal(isCoarsePointer(() => ({ matches: false })), false);
  assert.equal(isCoarsePointer(() => undefined), false);
  assert.equal(isCoarsePointer(), false);
  assert.equal(
    isCoarsePointer(() => {
      throw new Error("unsupported");
    }),
    false,
  );
});
