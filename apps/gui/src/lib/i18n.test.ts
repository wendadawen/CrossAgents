import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { besideHint, dictionaries, hasKey, missingKeys, setLocale, t } from "./i18n.ts";

test("beside hint uses Command on Mac", () => {
  assert.equal(besideHint("mac"), "⌘+单击或中键：在旁边打开");
});

test("beside hint preserves Windows wording", () => {
  assert.equal(besideHint("other"), "Ctrl+单击或中键：在旁边打开");
});

/** Files that take their strings from the dictionary. */
const MIGRATED = ["../Sidebar.tsx", "../views/Home.tsx", "../strips.tsx", "../views/Run.tsx", "./continuation.ts"];

/** Every literal key passed to `t(...)` in `file`. */
function keysIn(file: string): string[] {
  const src = readFileSync(new URL(file, import.meta.url), "utf8");
  return [...src.matchAll(/\bt\(\s*"([^"]+)"/g)].map((m) => m[1]);
}

test("every key the migrated files use is in the dictionary", () => {
  for (const file of MIGRATED) {
    const keys = keysIn(file);
    assert.ok(keys.length > 0, `${file} uses no keys`);
    const missing = keys.filter((k) => !hasKey(k));
    assert.deepEqual(missing, [], `${file} uses keys the dictionary lacks`);
  }
});

test("every locale has every key", () => {
  for (const [name, dict] of Object.entries(dictionaries)) {
    assert.deepEqual(missingKeys(dict), [], `${name} is missing keys`);
  }
  assert.deepEqual(missingKeys({ "common.clear": "Clear" }).includes("common.more"), true);
});

test("placeholders are filled, unknown ones are left alone", () => {
  assert.equal(t("common.more", { n: 3 }), "更多 (3)");
  assert.equal(t("sidebar.merged", { merged: 1, total: 4 }), "1/4 已合并");
  assert.equal(t("hub.offline", {}), "未连接：{reason}");
  assert.equal(t("home.run"), "工作组");
});

test("an unknown locale falls back to zh-CN", () => {
  setLocale("xx");
  assert.equal(t("nav.usage"), "用量");
  setLocale("zh-CN");
});

test("the words a work group shows follow the v4 glossary", () => {
  assert.equal(t("home.lead"), "Leader");
  assert.equal(t("home.start"), "开始");
  assert.equal(t("strip.continuationExhausted"), "Leader 停下了");
  assert.ok(hasKey("continuation.forbidden"));
});

/** Words docs/design/v4 §4 took off the interface: none of them may come back in the dictionary. */
const RETIRED = ["主导", "成员", "并发", "分阶段", "停滞提醒", "持续推进", "已合并", "阶段换档"];

test("the retired words are not in the dictionary's work-group keys", () => {
  for (const [key, text] of Object.entries(dictionaries["zh-CN"])) {
    if (key.startsWith("sidebar.")) continue; // the old sidebar (Sidebar.tsx) is on its way out
    for (const word of RETIRED) assert.ok(!String(text).includes(word), `${key} still says ${word}: ${text}`);
  }
});
