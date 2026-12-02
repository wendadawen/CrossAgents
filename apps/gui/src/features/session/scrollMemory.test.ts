import assert from "node:assert/strict";
import { test } from "node:test";
import {
  clearSessionScrolls,
  loadSessionScroll,
  resolveRestoredScrollTop,
  saveSessionScroll,
} from "./scrollMemory.ts";

test("scrollMemory remembers independent scroll positions when switching A -> B -> A", () => {
  clearSessionScrolls();
  saveSessionScroll("session-a", { scrollTop: 640, stick: false, anchorId: "m-12", anchorOffset: -40 });
  saveSessionScroll("session-b", { scrollTop: 0, stick: true });

  const backToA = loadSessionScroll("session-a");
  assert.deepEqual(backToA, { scrollTop: 640, stick: false, anchorId: "m-12", anchorOffset: -40 });
  assert.equal(loadSessionScroll("session-b")?.stick, true);
  assert.equal(loadSessionScroll("session-c"), undefined);
});

test("resolveRestoredScrollTop aligns anchor offset when present and falls back to saved scrollTop", () => {
  const saved = { scrollTop: 500, stick: false, anchorId: "m-5", anchorOffset: 24 };
  assert.equal(
    resolveRestoredScrollTop(saved, { currentTop: 224, containerTop: 100, currentScrollTop: 400 }),
    500,
  );
  assert.equal(resolveRestoredScrollTop(saved), 500);
});
