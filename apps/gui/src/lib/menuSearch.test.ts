import assert from "node:assert/strict";
import { test } from "node:test";
import { filterMenu } from "./menuSearch.ts";

const items = [
  { kind: "header" as const, key: "h-claude", label: "Claude · 工作账号" },
  { kind: "item" as const, key: "claude/opus", label: "Opus 5.5", metadata: { text: "opus" }, disabled: true },
  { kind: "item" as const, key: "claude/sonnet", label: "Sonnet 5.5", metadata: { text: "sonnet" } },
  { kind: "header" as const, key: "h-cursor", label: "Cursor" },
  { kind: "item" as const, key: "cursor/claude-opus-5", label: "Opus 5", metadata: { text: "claude-opus-5" } },
];

test("search matches names, IDs and section context without empty headers", () => {
  assert.deepEqual(filterMenu(items, " OPUS 5.5 "), [items[0], items[1]]);
  assert.deepEqual(filterMenu(items, "cursor opus"), [items[3], items[4]]);
  assert.deepEqual(filterMenu(items, "工作账号 sonnet"), [items[0], items[2]]);
  assert.deepEqual(filterMenu(items, "claude-opus-5"), [items[3], items[4]]);
  assert.deepEqual(filterMenu(items, "absent"), []);
  assert.deepEqual(filterMenu(items, "  "), items);
  assert.equal(filterMenu(items, "opus")[1].disabled, true);
});


test("search uses selection facts and explicit search text, not explanations", () => {
  const entries = [
    { kind: "item" as const, key: "a", label: "项目", metadata: { text: "/work/backend" }, tip: "项目说明" },
    { kind: "item" as const, key: "b", label: "操作", disabledReason: "正在执行", searchText: "别名" },
  ];
  assert.deepEqual(filterMenu(entries, "backend"), [entries[0]]);
  assert.deepEqual(filterMenu(entries, "别名"), [entries[1]]);
  assert.deepEqual(filterMenu(entries, "说明"), []);
  assert.deepEqual(filterMenu(entries, "正在执行"), []);
});
