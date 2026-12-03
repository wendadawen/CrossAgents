import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { registerServiceWorker } from "./push.ts";

const origWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const origNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");

afterEach(() => {
  if (origWindow) Object.defineProperty(globalThis, "window", origWindow);
  else Reflect.deleteProperty(globalThis, "window");
  if (origNavigator) Object.defineProperty(globalThis, "navigator", origNavigator);
  else Reflect.deleteProperty(globalThis, "navigator");
});

function installSwEnv(initialController: object | null) {
  let reloads = 0;
  const listeners = new Set<() => void>();
  const sw = {
    controller: initialController,
    addEventListener: (type: string, fn: () => void) => {
      if (type === "controllerchange") listeners.add(fn);
    },
    register: async () => ({ update: async () => {} }),
  };
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { location: { reload: () => { reloads += 1; } } },
  });
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { serviceWorker: sw },
  });
  return {
    sw,
    getReloads: () => reloads,
    fireControllerChange: (nextController: object | null) => {
      sw.controller = nextController;
      for (const fn of listeners) fn();
    },
  };
}

test("registerServiceWorker skips reload on first controller attach and reloads on subsequent SW update", async () => {
  const env = installSwEnv(null);
  await registerServiceWorker();
  assert.equal(env.getReloads(), 0);

  // First SW claims page: hadController flips to true, no reload yet
  env.fireControllerChange({ state: "activated" });
  assert.equal(env.getReloads(), 0);

  // Subsequent SW update takes control: MUST reload dynamically (even though controller was null at registration)
  env.fireControllerChange({ state: "activated" });
  assert.equal(env.getReloads(), 1);

  // Guard against duplicate reloads on repeated controllerchange
  env.fireControllerChange({ state: "activated" });
  assert.equal(env.getReloads(), 1);
});

test("registerServiceWorker reloads on first controllerchange when page already had a controller", async () => {
  const env = installSwEnv({ state: "activated" });
  await registerServiceWorker();
  env.fireControllerChange({ state: "activated" });
  assert.equal(env.getReloads(), 1);
});
