import assert from "node:assert/strict";
import { test } from "node:test";
import {
  clearBackHandlers,
  dispatchHardwareBack,
  hasActiveBackOverlay,
  registerBackHandler,
} from "./backStack.ts";

test("dispatchHardwareBack dismisses topmost LIFO overlay before changing route", () => {
  clearBackHandlers();
  const events: string[] = [];
  const offFirst = registerBackHandler(() => {
    events.push("first");
  });
  const offSecond = registerBackHandler(() => {
    events.push("second");
  });
  assert.equal(hasActiveBackOverlay(), true);

  let navigated: string[] | undefined;
  const handledTop = dispatchHardwareBack(["s", "a1"], (...parts) => {
    navigated = parts;
  });
  assert.equal(handledTop, true);
  assert.deepEqual(events, ["second"]);
  assert.equal(navigated, undefined);

  offSecond();
  const handledNext = dispatchHardwareBack(["s", "a1"], (...parts) => {
    navigated = parts;
  });
  assert.equal(handledNext, true);
  assert.deepEqual(events, ["second", "first"]);
  assert.equal(navigated, undefined);

  offFirst();
  assert.equal(hasActiveBackOverlay(), false);
});

test("dispatchHardwareBack falls through handlers returning false and steps up route hierarchy", () => {
  clearBackHandlers();
  const off = registerBackHandler(() => false);
  let target: string[] | undefined;
  assert.equal(
    dispatchHardwareBack(["runs", "r1", "tasks", "t2"], (...parts) => {
      target = parts;
    }),
    true,
  );
  assert.deepEqual(target, ["runs", "r1"]);

  target = undefined;
  assert.equal(
    dispatchHardwareBack([], (...parts) => {
      target = parts;
    }),
    false,
  );
  assert.equal(target, undefined);
  off();
});
