import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { dictionaries, hasKey, missingKeys, setLocale, t } from "./i18n.ts";

/** Files that take their strings from the dictionary. */
const MIGRATED = [
  "../features/home/HomeComposer.tsx",
  "../features/home/HomePage.tsx",
  "../views/run/TaskRowPicks.tsx",
  "./continuation.ts",
];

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
  assert.deepEqual(missingKeys({ "home.lead": "Leader" }).includes("home.start"), true);
});

test("placeholders are filled, unknown ones are left alone", () => {
  dictionaries["test-vars"] = { "home.greeting": "你好 {name} ({n})" };
  try {
    setLocale("test-vars");
    assert.equal(t("home.greeting", { name: "Ada", n: 3 }), "你好 Ada (3)");
    assert.equal(t("home.greeting", { name: "Ada" }), "你好 Ada ({n})");
    assert.equal(t("home.lead"), "Leader");
  } finally {
    delete dictionaries["test-vars"];
    setLocale("zh-CN");
  }
});

test("an unknown locale falls back to zh-CN", () => {
  setLocale("xx");
  assert.equal(t("home.greeting"), "今天要做什么？");
  setLocale("zh-CN");
});

test("the words a work group shows follow the current glossary", () => {
  assert.equal(t("home.lead"), "Leader");
  assert.equal(t("home.start"), "开始");
  assert.ok(hasKey("continuation.forbidden"));
});

/** Retired interface terms: none of them may come back in the dictionary. */
const RETIRED = ["主导", "成员", "并发", "分阶段", "停滞提醒", "持续推进", "已合并", "阶段换档"];

test("the retired words are not in the dictionary's work-group keys", () => {
  for (const [key, text] of Object.entries(dictionaries["zh-CN"])) {
    for (const word of RETIRED) assert.ok(!String(text).includes(word), `${key} still says ${word}: ${text}`);
  }
});
