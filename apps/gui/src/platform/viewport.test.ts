import assert from "node:assert/strict";
import { test } from "node:test";
import { startPhoneViewport } from "./viewport.ts";

test("startPhoneViewport is a no-op without a visual viewport", () => {
  const stop = startPhoneViewport();
  assert.equal(typeof stop, "function");
  stop();
});

test("touch viewport publishes visual-only resize, stable screen orientation and pinch zoom", () => {
  const viewport = Object.assign(new EventTarget(), { height: 844, scale: 1 });
  const screen = { orientation: { type: "portraitPrimary" }, width: 390, height: 844 };
  const win = Object.assign(new EventTarget(), {
    visualViewport: viewport, screen, innerHeight: 844, innerWidth: 390,
    scrollX: 0, scrollY: 0, matchMedia: () => ({ matches: true }),
    scrollTo(x: number, y: number) { this.scrollX = x; this.scrollY = y; },
  });
  const styles = new Map<string, string>();
  const classes = new Set<string>();
  const root = {
    style: {
      setProperty: (name: string, value: string) => styles.set(name, value),
      removeProperty: (name: string) => styles.delete(name),
    },
    classList: {
      toggle: (name: string, on: boolean) => on ? classes.add(name) : classes.delete(name),
      remove: (name: string) => classes.delete(name),
    },
  };
  const globals = ["window", "document"] as const;
  const originals = globals.map(name => Object.getOwnPropertyDescriptor(globalThis, name));
  Object.defineProperty(globalThis, "window", { configurable: true, value: win });
  Object.defineProperty(globalThis, "document", { configurable: true, value: { documentElement: root } });
  const stop = startPhoneViewport();
  try {
    assert.equal(styles.get("--app-height"), "844px");
    viewport.height = 520;
    win.scrollY = 60;
    viewport.dispatchEvent(new Event("resize"));
    assert.equal(win.innerHeight, 844, "layout viewport did not resize");
    assert.equal(styles.get("--app-height"), "520px");
    assert.equal(classes.has("ca-keyboard"), true);
    assert.equal(win.scrollY, 0);

    // With adjustResize the layout viewport also shrinks, even past a square aspect ratio.
    win.innerHeight = 300;
    viewport.height = 300;
    win.dispatchEvent(new Event("resize"));
    assert.equal(styles.get("--app-height"), "300px");
    assert.equal(classes.has("ca-keyboard"), true);

    win.innerHeight = 844;
    viewport.height = 844;
    win.dispatchEvent(new Event("resize"));
    screen.orientation.type = "landscapePrimary";
    win.dispatchEvent(new Event("orientationchange")); // old portrait viewport for this event
    win.innerHeight = 390;
    win.innerWidth = 844;
    viewport.height = 390;
    win.dispatchEvent(new Event("resize"));
    assert.equal(classes.has("ca-keyboard"), false);
    viewport.scale = 1.5;
    viewport.height = 260;
    viewport.dispatchEvent(new Event("resize"));
    assert.equal(styles.has("--app-height"), false);
    assert.equal(classes.has("ca-keyboard"), false);
  } finally {
    stop();
    globals.forEach((name, index) => {
      const descriptor = originals[index];
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else Reflect.deleteProperty(globalThis, name);
    });
  }
});
