import assert from "node:assert/strict";
import { test } from "node:test";
import { WORK_RENAMED_TOAST, workTitleChange } from "./workTitle.ts";

test("a changed title is saved trimmed", () => {
  assert.equal(workTitleChange("  登录页改版  ", "很长很长的第一轮请求原文"), "登录页改版");
});

test("a blank title is not saved, whatever the current one is", () => {
  assert.equal(workTitleChange("", "登录页"), undefined);
  assert.equal(workTitleChange("   ", "登录页"), undefined);
});

test("an unchanged title is not saved again", () => {
  assert.equal(workTitleChange("登录页", "登录页"), undefined);
  assert.equal(workTitleChange(" 登录页 ", "登录页"), undefined);
});

test("the success toast names the group", () => {
  assert.equal(WORK_RENAMED_TOAST, "已更新工作组名称");
});
