import assert from "node:assert/strict";
import { test } from "node:test";
import { startPhoneViewport } from "./viewport.ts";

test("startPhoneViewport is a no-op without a visual viewport", () => {
  const stop = startPhoneViewport();
  assert.equal(typeof stop, "function");
  stop();
});
