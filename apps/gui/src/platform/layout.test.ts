import assert from "node:assert/strict";
import { test } from "node:test";
import { getLayout, layoutForWidth, registerShellRoot, resetLayoutForTest, subscribeLayout } from "./layout.ts";

test("layoutForWidth cuts at 720 and 1180", () => {
  assert.equal(layoutForWidth(0), "narrow");
  assert.equal(layoutForWidth(390), "narrow");
  assert.equal(layoutForWidth(719), "narrow");
  assert.equal(layoutForWidth(720), "medium");
  assert.equal(layoutForWidth(1179), "medium");
  assert.equal(layoutForWidth(1180), "wide");
  assert.equal(layoutForWidth(2560), "wide");
});

test("a registered shell root drives the tier through its observer", () => {
  let push: (w: number) => void = () => {};
  let observed: unknown = null;
  let disconnected = 0;
  resetLayoutForTest((onWidth) => {
    push = onWidth;
    return { observe: (el) => (observed = el), disconnect: () => disconnected++ };
  });
  assert.equal(getLayout(), "wide");
  const seen: string[] = [];
  const off = subscribeLayout(() => seen.push(getLayout()));
  const el = { getBoundingClientRect: () => ({ width: 800 }) } as unknown as Element;
  registerShellRoot(el);
  assert.equal(observed, el);
  assert.equal(getLayout(), "medium");
  push(390);
  assert.equal(getLayout(), "narrow");
  push(400); // same tier: no notification
  push(1300);
  assert.deepEqual(seen, ["medium", "narrow", "wide"]);
  registerShellRoot(null);
  assert.equal(disconnected, 1);
  off();
});

test("without ResizeObserver the registered root still gets its measured tier", () => {
  resetLayoutForTest(() => null);
  registerShellRoot({ getBoundingClientRect: () => ({ width: 500 }) } as unknown as Element);
  assert.equal(getLayout(), "narrow");
  registerShellRoot(null);
});
