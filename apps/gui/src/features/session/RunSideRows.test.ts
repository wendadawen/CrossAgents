import assert from "node:assert/strict";
import { test } from "node:test";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { linesOf } from "./runModel.ts";

const task = (over: Partial<Task>): Task =>
  ({ id: "t", key: "a", title: "A", depends_on: [], assignee: null, worker_template: null, status: "running", attempts: 1, report: { checks: [] }, created_at: "2026-11-30T01:00:00Z", ...over }) as unknown as Task;
const run = (over: Partial<Run> = {}): Run =>
  ({ id: "run-1", work_id: "work-1", config: { worker: "" }, status: "running", plan: [{ key: "a", title: "老标题", assignee: "lyra", spec: { goal: "A" }, depends_on: [] }, { key: "b", title: "B", assignee: null, spec: { goal: "B" }, depends_on: ["a"] }], ...over }) as unknown as Run;

test("tasks added after approval show, with their own title and state", () => {
  const rows = linesOf(run(), [
    task({ id: "t2", key: "late", title: "后加的", status: "pending", created_at: "2026-11-30T03:00:00Z", depends_on: ["a"] }),
    task({ id: "t1", key: "a", title: "改过的标题", status: "merged", worker_template: "w1", created_at: "2026-11-30T01:00:00Z" }),
  ], [{ id: "w1", name: "Worker" } as import("@bindings/Agent").Agent]);
  assert.deepEqual(rows.map((r) => r.key), ["t1", "t2"]);
  assert.equal(rows[0].title, "改过的标题");
  assert.equal(rows[0].word.word, "完成");
  assert.equal(rows[0].href, "#/work/work-1/run-1/t1");
  assert.equal(rows[0].who?.id, "w1");
  assert.equal(rows[1].word.word, "排队");
  assert.match(rows[1].tip, /依赖 a/);
});

test("a plan still waiting for approval shows the plan", () => {
  const rows = linesOf(run({ status: "awaiting_approval" }), [], [{ id: "lyra" } as import("@bindings/Agent").Agent]);
  assert.deepEqual(rows.map((r) => [r.key, r.word.word, r.who?.id]), [["a", "等你", "lyra"], ["b", "等你", undefined]]);
});

test("a reassigned task shows the teammate doing it, with the plan's one in the hover", () => {
  const orion = { id: "id-orion", name: "Orion" };
  const suki = { id: "id-suki", name: "Suki" };
  const agents = [orion, suki] as unknown as import("@bindings/Agent").Agent[];
  const rows = linesOf(run(), [task({ assignee: "id-orion", worker_template: "id-suki" })], agents);
  assert.equal(rows[0].who?.id, "id-orion");
  assert.match(rows[0].tip, /原定 Suki，改派给 Orion/);
  // Not sent out yet: the plan's teammate.
  assert.equal(linesOf(run(), [task({ assignee: null, worker_template: "id-suki" })], agents)[0].who?.id, "id-suki");
});
