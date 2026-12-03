import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { bindBrowserLifecycle, type SlotLifecycleHost } from "./slotLifecycle.ts";

type Registry = Map<string, Set<unknown>>;

function fakeTarget(registry: Registry, name: string) {
  return {
    addEventListener(type: string, fn: unknown) {
      const key = `${name}:${type}`;
      registry.set(key, (registry.get(key) ?? new Set()).add(fn));
    },
    removeEventListener(type: string, fn: unknown) {
      registry.get(`${name}:${type}`)?.delete(fn);
    },
  };
}

const live = (registry: Registry) => [...registry.values()].reduce((n, set) => n + set.size, 0);

afterEach(() => {
  Reflect.deleteProperty(globalThis, "document");
  Reflect.deleteProperty(globalThis, "window");
});

test("bindBrowserLifecycle returns a disposer that removes every listener it added", () => {
  const registry: Registry = new Map();
  Object.defineProperty(globalThis, "document", { value: { ...fakeTarget(registry, "document"), visibilityState: "visible" }, configurable: true });
  Object.defineProperty(globalThis, "window", { value: fakeTarget(registry, "window"), configurable: true });

  const host = { platform: "android", slots: new Map() } as unknown as SlotLifecycleHost;
  const dispose = bindBrowserLifecycle(host, () => {});
  assert.deepEqual([...registry.keys()].sort(), ["document:visibilitychange", "window:focus", "window:offline", "window:online", "window:pageshow"]);
  assert.equal(live(registry), 5);

  dispose();
  assert.equal(live(registry), 0);
  dispose();
  assert.equal(live(registry), 0);
});
