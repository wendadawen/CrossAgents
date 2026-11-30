import assert from "node:assert/strict";
import test from "node:test";
import { relationKind, relationText } from "./relations.ts";

const base = { name: "w-12ccab-misc" };

test("relationText says what the agent is doing now", () => {
  assert.equal(relationText({ ...base, now: { kind: "lead", run_id: "r", run_title: "登录页", task_key: null } }), "Leader，登录页");
  assert.equal(relationText({ ...base, now: { kind: "working", run_id: "r", run_title: "登录页", task_key: "api" } }), "在做 #api");
  assert.equal(relationText({ ...base, now: { kind: "reviewing", run_id: "r", run_title: "登录页", task_key: "ui" } }), "在审 #ui");
  assert.equal(relationText({ ...base, now: null }), "空闲");
});

test("relationText degrades when the hub does not send now", () => {
  assert.equal(relationText(base), "");
  assert.equal(relationText({ ...base, now: { kind: "planner" } }), "");
  assert.equal(relationKind(base), undefined);
  assert.equal(relationKind({ ...base, now: null }), "idle");
});

