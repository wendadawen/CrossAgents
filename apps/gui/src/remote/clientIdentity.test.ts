import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import {
  CLIENT_NAME_KEY,
  defaultClientName,
  getClientName,
  setStoredClientName,
  validateClientName,
} from "./clientIdentity.ts";

function installMemoryStorage() {
  const data = new Map<string, string>();
  const storage: Storage = {
    get length() { return data.size; },
    clear() { data.clear(); },
    getItem(key: string) { return data.has(key) ? data.get(key)! : null; },
    key(index: number) { return [...data.keys()][index] ?? null; },
    removeItem(key: string) { data.delete(key); },
    setItem(key: string, value: string) { data.set(key, String(value)); },
  };
  Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true, writable: true });
  return storage;
}

beforeEach(() => {
  installMemoryStorage();
});

test("validateClientName enforces Hub's exact Unicode 1-64 non-control rules", () => {
  assert.deepEqual(validateClientName("  主力手机 📱  "), { ok: true, value: "主力手机 📱" });
  assert.equal(validateClientName("").ok, false);
  assert.equal(validateClientName("   ").ok, false);
  assert.equal(validateClientName("a\nb").ok, false);
  assert.equal(validateClientName("a\u0000b").ok, false);
  assert.equal(validateClientName("a\u007fb").ok, false);
  assert.deepEqual(validateClientName("名".repeat(64)), { ok: true, value: "名".repeat(64) });
  assert.equal(validateClientName("名".repeat(65)).ok, false);
  // Surrogate pair emoji counts as 1 Unicode code point, not 2 UTF-16 code units.
  assert.equal(validateClientName("🚀".repeat(64)).ok, true);
  assert.equal(validateClientName("🚀".repeat(65)).ok, false);
});

test("getClientName falls back to platform default and persists updates", () => {
  assert.equal(defaultClientName("android"), "我的 Android");
  assert.equal(getClientName("android"), "我的 Android");
  assert.equal(getClientName("web"), "我的浏览器");

  assert.equal(setStoredClientName("  办公室 iPad  "), "办公室 iPad");
  assert.equal(localStorage.getItem(CLIENT_NAME_KEY), "办公室 iPad");
  assert.equal(getClientName("web"), "办公室 iPad");

  // Invalid stored value falls back cleanly to default.
  localStorage.setItem(CLIENT_NAME_KEY, "bad\ncontrol");
  assert.equal(getClientName("android"), "我的 Android");

  assert.throws(() => setStoredClientName("   "), /不能为空/);
  assert.throws(() => setStoredClientName("x".repeat(65)), /64/);
});
