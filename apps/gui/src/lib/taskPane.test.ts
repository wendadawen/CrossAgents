import assert from "node:assert/strict";
import { test } from "node:test";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { paneRows } from "./taskPane.ts";

const task = (over: Partial<Task>): Task =>
  ({ id: "t", key: "a", title: "A", depends_on: [], assignee: null, worker_template: null, status: "running", attempts: 1, report: { checks: [] }, created_at: "2026-11-30T01:00:00Z", ...over }) as unknown as Task;
const run = (over: Partial<Run> = {}): Run =>
  ({ status: "running", plan: [{ key: "a", title: "老标题", assignee: "lyra", depends_on: [] }, { key: "b", title: "B", assignee: null, depends_on: ["a"] }], ...over }) as unknown as Run;

test("tasks added after approval show, with their own title and state", () => {
  const rows = paneRows(run(), [
    task({ id: "t2", key: "late", title: "后加的", status: "pending", created_at: "2026-11-30T03:00:00Z", depends_on: ["a"] }),
    task({ id: "t1", key: "a", title: "改过的标题", status: "merged", worker_template: "w1", created_at: "2026-11-30T01:00:00Z" }),
  ]);
  assert.deepEqual(rows.map((r) => r.key), ["a", "late"]);
  assert.equal(rows[0].title, "改过的标题");
  assert.equal(rows[0].word.word, "完成");
  assert.equal(rows[0].doer, "w1");
  assert.equal(rows[1].word.word, "排队");
  assert.deepEqual(rows[1].after, ["a"]);
});

test("a plan still waiting for approval shows the plan", () => {
  const rows = paneRows(run({ status: "awaiting_approval" }), []);
  assert.deepEqual(rows.map((r) => [r.key, r.word.word, r.doer]), [["a", "等你", "lyra"], ["b", "等你", null]]);
});

test("a reassigned task shows the teammate doing it, with the plan's one in the hover", () => {
  const orion = { id: "id-orion", name: "Orion" };
  const suki = { id: "id-suki", name: "Suki" };
  const session = { id: "s1", name: "w-1-a", session_of: { id: "id-orion", name: "Orion", task_key: "a" } };
  const agents = [orion, suki, session] as unknown as import("@bindings/Agent").Agent[];
  const rows = paneRows(run(), [task({ assignee: "s1", worker_template: "id-suki" })], agents);
  assert.equal(rows[0].doer, "id-orion");
  assert.equal(rows[0].doerNote, "原定 Suki，改派给 Orion");
  // Not sent out yet: the plan's teammate.
  assert.equal(paneRows(run(), [task({ assignee: null, worker_template: "id-suki" })], agents)[0].doer, "id-suki");
});
