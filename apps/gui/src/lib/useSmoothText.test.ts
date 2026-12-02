import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { stepSmoothFrame } from "./streamingText.ts";

test("stepSmoothFrame advances across multiple rAF ticks even when React 19 state updates are deferred", () => {
  const target = "This is a multi-frame streaming assistant reply that must not stall after frame 1.";
  const shownRef = { current: 0 };
  const committedLengths: unknown[] = [];

  // Simulate React 19 batched setter: records concrete values without re-rendering between frames.
  const setShownLen = (next: number) => {
    committedLengths.push(next);
  };

  let frames = 0;
  let more = true;
  while (more && frames < 100) {
    more = stepSmoothFrame(target, shownRef, 16.67, setShownLen);
    frames++;
  }

  assert.ok(frames >= 2, `expected multi-frame reveal, finished in ${frames} frame(s)`);
  assert.equal(more, false);
  assert.equal(shownRef.current, target.length);
  assert.equal(committedLengths.length, frames);
  for (const val of committedLengths) {
    assert.equal(typeof val, "number", "setShownLen must always receive a concrete number");
  }
  assert.equal(committedLengths[committedLengths.length - 1], target.length);
});

test("useSmoothText never mutates a flag inside a React state updater callback", () => {
  const src = readFileSync(fileURLToPath(new URL("./useSmoothText.ts", import.meta.url)), "utf8");
  assert.equal(/setShownLen\s*\(\s*\([^)]*\)\s*=>/.test(src), false);
});
