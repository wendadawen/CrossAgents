import assert from "node:assert/strict";
import { test } from "node:test";
import { startWindowPointerDrag } from "./pointerDrag.ts";

test("startWindowPointerDrag cleans up listeners and body class on pointercancel and unmount", () => {
  const listeners = new Map<string, Set<EventListener>>();
  const classes = new Set<string>();
  const origWindow = globalThis.window;
  const origDocument = globalThis.document;

  Object.defineProperty(globalThis, "window", {
    value: {
      addEventListener(type: string, fn: EventListener) {
        if (!listeners.has(type)) listeners.set(type, new Set());
        listeners.get(type)!.add(fn);
      },
      removeEventListener(type: string, fn: EventListener) {
        listeners.get(type)?.delete(fn);
      },
    },
    configurable: true,
  });
  Object.defineProperty(globalThis, "document", {
    value: {
      body: {
        classList: {
          add(c: string) {
            classes.add(c);
          },
          remove(c: string) {
            classes.delete(c);
          },
        },
      },
    },
    configurable: true,
  });

  try {
    let moved = 0;
    const stop1 = startWindowPointerDrag(() => {
      moved++;
    });
    assert.equal(classes.has("col-resizing"), true);
    assert.equal(listeners.get("pointermove")?.size, 1);
    assert.equal(listeners.get("pointerup")?.size, 1);
    assert.equal(listeners.get("pointercancel")?.size, 1);

    // Simulate pointercancel
    for (const fn of [...(listeners.get("pointercancel") ?? [])]) {
      fn(new Event("pointercancel"));
    }
    assert.equal(classes.has("col-resizing"), false);
    assert.equal(listeners.get("pointermove")?.size, 0);
    assert.equal(listeners.get("pointerup")?.size, 0);
    assert.equal(listeners.get("pointercancel")?.size, 0);

    // Simulate unmount cleanup without pointerup/pointercancel
    const stop2 = startWindowPointerDrag(() => {
      moved++;
    });
    assert.equal(classes.has("col-resizing"), true);
    stop2();
    stop2(); // idempotent
    assert.equal(classes.has("col-resizing"), false);
    assert.equal(listeners.get("pointermove")?.size, 0);
    assert.equal(listeners.get("pointerup")?.size, 0);
    assert.equal(listeners.get("pointercancel")?.size, 0);
    assert.equal(moved, 0);
    stop1();
  } finally {
    Object.defineProperty(globalThis, "window", { value: origWindow, configurable: true });
    Object.defineProperty(globalThis, "document", { value: origDocument, configurable: true });
  }
});
