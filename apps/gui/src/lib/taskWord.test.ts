import assert from "node:assert/strict";
import { test } from "node:test";
import type { Task } from "@bindings/Task";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import { taskWord } from "./taskWord.ts";

const task = (status: Task["status"]): Task => ({ status, attempts: 1, depends_on: [] }) as Task;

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
