import assert from "node:assert/strict";
import test from "node:test";
import { notifyHostScopeChange, resetHostScopeForTests } from "./hostScope.ts";
import { favoriteKey, getModelFavorites, toggleFavorite, toggleFavoriteList } from "./modelFavorites.ts";

test("favoriteKey encodes plugin, model, and optional account", () => {
  assert.equal(favoriteKey("codex", "gpt-5.4"), "codex:gpt-5.4");
  assert.equal(favoriteKey("codex", "gpt-5.4", "work"), "codex:gpt-5.4@work");
});

test("toggleFavoriteList adds to front and removes cleanly", () => {
  const a = toggleFavoriteList([], "codex:gpt-5.4");
  assert.deepEqual(a, ["codex:gpt-5.4"]);
  const b = toggleFavoriteList(a, "claude:opus");
  assert.deepEqual(b, ["claude:opus", "codex:gpt-5.4"]);
  const c = toggleFavoriteList(b, "codex:gpt-5.4");
  assert.deepEqual(c, ["claude:opus"]);
});

function memoryStorage(): Storage {
  const map = new Map<string, string>();
  return {
    get length() { return map.size; },
    clear: () => map.clear(),
    getItem: (k) => map.get(k) ?? null,
    key: (i) => [...map.keys()][i] ?? null,
    removeItem: (k) => void map.delete(k),
    setItem: (k, v) => void map.set(k, String(v)),
  };
}

test("favourites are scoped per host and dropped with a forgotten host", () => {
  Object.defineProperty(globalThis, "localStorage", { value: memoryStorage(), configurable: true, writable: true });
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
  toggleFavorite("codex:gpt-5.4");
  assert.deepEqual([...getModelFavorites()], ["codex:gpt-5.4"]);

  notifyHostScopeChange("host-b", ["host-a", "host-b"]);
  assert.deepEqual([...getModelFavorites()], []);
  toggleFavorite("claude:opus");

  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
  assert.deepEqual([...getModelFavorites()], ["codex:gpt-5.4"]);

  notifyHostScopeChange("host-a", ["host-a"]);
  assert.equal(localStorage.getItem("crossagents.modelFavorites@host-b"), null);
  assert.equal(localStorage.getItem("crossagents.modelFavorites@host-a"), '["codex:gpt-5.4"]');
  resetHostScopeForTests();
});
