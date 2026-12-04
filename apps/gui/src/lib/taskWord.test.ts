import assert from "node:assert/strict";
import { test } from "node:test";
import type { Task } from "@bindings/Task";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import { taskWord } from "./taskWord.ts";

const task = (status: Task["status"]): Task => ({
  id: "task-1",
  run_id: "run-1",
  key: "test",
  title: "Test",
  spec: { goal: "Test", scope: { allow: [], deny: [] }, interfaces: [], acceptance: [], references: [] },
  depends_on: [],
  issuer: null,
  assignee: null,
  reviewer: null,
  worker_template: null,
  reviewer_template: null,
  worker_fresh: true,
  worker_restore: false,
  reviewer_fresh: true,
  status,
  attempts: 1,
  runs: [],
  nudges: 0,
  branch: null,
  worktree: null,
  report: {
    summary: null,
    checks: [],
    diff_stat: null,
    failure: null,
    question: null,
    question_message: null,
    review: null,
    rework: [],
    verification: null,
    verified_sha: null,
    interrupted: false,
    unchecked: false,
    forced: null,
  },
  parent: null,
  progress: null,
  handoffs: [],
  created_at: "2026-12-01T00:00:00Z",
  updated_at: "2026-12-01T00:00:00Z",
});

test("terminal task segments use the actual result even with stale live activity", () => {
  const activities: ExecutionActivity[] = ["working", "retrying", "waiting_human", "stalled"];
  for (const [status, tone] of [["merged", "ok"], ["failed", "back"], ["cancelled", "off"]] as const) {
    for (const activity of activities) {
      assert.equal(taskWord(task(status), [], activity).tone, tone);
    }
  }
  assert.equal(taskWord(task("running"), [], "stalled").word, "卡住");
  assert.equal(taskWord(task("running"), [], "waiting_human").word, "等你");
  assert.equal(taskWord(task("passed"), []).tone, "wait");
});

test("task words retain force and historical uncertainty across completed tasks", () => {
  const forced = task("merged");
  forced.report.forced = "manual decision";
  assert.equal(taskWord(forced, []).word, "完成 · 强制验收");
  const historical = task("passed");
  historical.report.checks = [{ command: "test", execution_id: null, output: "old output", outcome: { kind: "unknown", phase: "unknown", reason: "evidence_unavailable", pid: null } }];
  assert.equal(taskWord(historical, []).word, "历史结果未知");
  assert.equal(taskWord(historical, [], "waiting_human").word, "历史结果未知");
});
