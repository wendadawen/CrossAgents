import assert from "node:assert/strict";
import { test } from "node:test";
import type { BackgroundResponse } from "@bindings/BackgroundResponse";
import { scopedBackground } from "./backgroundScope.ts";

const bg = {
  reminders: [
    { reminder: { id: "r1", owner: "A" }, run_id: "run1" },
    { reminder: { id: "r2", owner: "B" }, run_id: "run1" },
  ],
  watches: [
    { watch: { id: "w1", owner: "A" }, run_id: null },
    { watch: { id: "w2", owner: "B" }, run_id: null },
  ],
  verifying: [
    { task_id: "t1", assignee: "A", run_id: "run1" },
    { task_id: "t2", assignee: "B", run_id: "run1" },
  ],
} as unknown as BackgroundResponse;

test("a conversation sees only its own items, even inside a shared run", () => {
  const out = scopedBackground(bg, { agent: "A", run: "run1" });
  assert.deepEqual(out.reminders.map((r) => r.reminder.id), ["r1"]);
  assert.deepEqual(out.watches.map((w) => w.watch.id), ["w1"]);
  assert.deepEqual(out.verifying.map((v) => v.task_id), ["t1"]);
});

test("a run's page, with no conversation followed, shows the run's items", () => {
  const out = scopedBackground(bg, { run: "run1" });
  assert.equal(out.reminders.length, 2);
  assert.equal(out.watches.length, 0);
});

test("nothing in front leaves the board whole", () => {
  assert.equal(scopedBackground(bg, {}), bg);
});
