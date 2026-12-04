import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { WORK_RENAMED_TOAST } from "./workTitle.ts";

test("the success toast names the group", () => {
  assert.equal(WORK_RENAMED_TOAST, "已更新团队名称");
});

test("the shared title editor requires asynchronous saves and owns closing", () => {
  const read = (path: string) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
  const editor = read("lib/WorkTitleEditor.tsx");
  assert.match(editor, /onSave: \(title: string\) => Promise<unknown>/);
  assert.match(editor, /await onSave\(next\)/);
  assert.match(editor, /next === undefined/);
  assert.match(editor, /title: SessionTitle/);
  assert.match(editor, /onClose: \(\) => void/);
  assert.match(editor, /catch \(err\) \{[\s\S]*?return;\s*\}\s*onClose\(\);/);
  assert.doesNotMatch(editor, /onCancel/);

  for (const path of [
    "views/Work.tsx",
    "features/session/SessionHeaderTitle.tsx",
    "features/conversation-list/ConversationRow.tsx",
  ]) {
    const invocation = read(path).match(/<WorkTitleEditor[\s\S]*?\/>/)?.[0];
    assert.ok(invocation, path);
    assert.match(invocation, /onClose=/, path);
    assert.doesNotMatch(invocation, /onCancel=/, path);
  }
  for (const path of [
    "features/conversation-list/ConversationRow.tsx",
    "features/conversation-list/ConversationList.tsx",
  ]) {
    assert.match(read(path), /onRename: \(row: RowModel, title: string\) => Promise<void>/, path);
  }
});
