import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { exportPreferences, importPreferences } from "./preferencesTransfer.ts";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "react") {
      try {
        return nextResolve(specifier, context);
      } catch {
        return {
          url: "data:text/javascript,export function useSyncExternalStore(_sub, get){return get();}",
          shortCircuit: true,
        };
      }
    }
    return nextResolve(specifier, context);
  },
});

const KEY = "crossagents.theme";

function makeStorage(entries: Array<[string, string]> = []) {
  const values = new Map(entries);
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    removeItem: (key: string) => {
      values.delete(key);
    },
  } as unknown as Storage;
}

function installBrowserEnv(initialTheme?: string) {
  const storage = makeStorage(initialTheme === undefined ? [] : [[KEY, initialTheme]]);
  const dataset: Record<string, string | undefined> = {};
  const listeners = new Map<string, Array<(e: unknown) => void>>();
  const win = {
    addEventListener: (type: string, fn: (e: unknown) => void) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    crossagents: undefined,
  };
  Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true, writable: true });
  Object.defineProperty(globalThis, "document", {
    value: { documentElement: { dataset } },
    configurable: true,
    writable: true,
  });
  Object.defineProperty(globalThis, "window", { value: win, configurable: true, writable: true });
  return { storage, dataset };
}

let seq = 0;
async function loadFreshTheme(initialTheme?: string) {
  const env = installBrowserEnv(initialTheme);
  const mod = (await import(`./theme.ts?case=${++seq}`)) as typeof import("./theme.ts");
  return { ...env, ...mod };
}

test("FONT_SIZES exposes the 4 standard choices and defaults cleanly when storage is empty", async () => {
  const { FONT_SIZES, startTheme, dataset } = await loadFreshTheme();
  assert.deepEqual(FONT_SIZES, [
    { key: "sm", label: "小" },
    { key: "md", label: "标准" },
    { key: "lg", label: "大" },
    { key: "xl", label: "特大" },
  ]);
  startTheme();
  assert.equal(dataset.fontSize, "md");
  assert.equal(dataset.theme, "light");
});

test("legacy saved { mode } JSON without fontSize defaults fontSize to md", async () => {
  const { startTheme, dataset, parseTheme } = await loadFreshTheme('{"mode":"dark"}');
  assert.deepEqual(parseTheme('{"mode":"dark"}'), { mode: "dark", fontSize: "md" });
  assert.deepEqual(parseTheme('{"mode":"invalid","fontSize":"huge"}'), { mode: "system", fontSize: "md" });
  assert.deepEqual(parseTheme("not-json"), { mode: "system", fontSize: "md" });
  startTheme();
  assert.equal(dataset.theme, "dark");
  assert.equal(dataset.fontSize, "md");
});

test("setTheme updates fontSize and mode independently, persists to localStorage, and updates dataset", async () => {
  const { startTheme, setTheme, storage, dataset } = await loadFreshTheme('{"mode":"light"}');
  startTheme();
  assert.equal(dataset.theme, "light");
  assert.equal(dataset.fontSize, "md");

  setTheme({ fontSize: "lg" });
  assert.equal(dataset.fontSize, "lg");
  assert.equal(dataset.theme, "light");
  assert.deepEqual(JSON.parse(storage.getItem(KEY) ?? "null"), { mode: "light", fontSize: "lg" });

  setTheme({ mode: "dark" });
  assert.equal(dataset.theme, "dark");
  assert.equal(dataset.fontSize, "lg");
  assert.deepEqual(JSON.parse(storage.getItem(KEY) ?? "null"), { mode: "dark", fontSize: "lg" });

  for (const size of ["sm", "md", "lg", "xl"] as const) {
    setTheme({ fontSize: size });
    assert.equal(dataset.fontSize, size);
  }
});

test("preferences transfer preserves fontSize inside crossagents.theme", async () => {
  const { setTheme, storage } = await loadFreshTheme();
  setTheme({ mode: "dark", fontSize: "xl" });
  const exported = exportPreferences(storage);
  const target = makeStorage();
  importPreferences(exported, target);
  assert.deepEqual(JSON.parse(target.getItem(KEY) ?? "null"), { mode: "dark", fontSize: "xl" });
});
