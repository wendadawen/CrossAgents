import assert from "node:assert/strict";
import { test } from "node:test";
import { autoFocusAllowed, isApplePlatform, prefersDark, readInputMode } from "./input.ts";

test("readInputMode maps (pointer: coarse) to touch", () => {
  assert.equal(readInputMode(() => ({ matches: true })), "touch");
  assert.equal(readInputMode(() => ({ matches: false })), "pointer");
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

test("prefersDark reads (prefers-color-scheme: dark) safely", () => {
  assert.equal(prefersDark((q) => ({ matches: q === "(prefers-color-scheme: dark)" })), true);
  assert.equal(prefersDark(() => ({ matches: false })), false);
  assert.equal(prefersDark(), false);
  assert.equal(
    prefersDark(() => {
      throw new Error("unsupported");
    }),
    false,
  );
});

test("isApplePlatform detects macOS user agents", () => {
  assert.equal(isApplePlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"), true);
  assert.equal(isApplePlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"), false);
  assert.equal(isApplePlatform(""), false);
});
