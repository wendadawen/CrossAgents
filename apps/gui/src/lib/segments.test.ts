import assert from "node:assert/strict";
import { test } from "node:test";
import type { Task } from "@bindings/Task";
import { segmentAnchor, segmentsOf } from "./segments.ts";

const task = (over: Partial<Task>): Task =>
  ({
    id: "t",
    run_id: "r1",
    key: "a",
    title: "A",
    depends_on: [],
    assignee: null,
    reviewer: null,
    worker_template: null,
    reviewer_template: null,
    status: "running",
    attempts: 1,
    runs: [],
    report: { checks: [] },
    updated_at: "2026-11-30T05:00:00Z",
    ...over,
  }) as unknown as Task;

const run = (agent: string, started_at: string, ended_at: string | null = null) => ({ index: 1, started_at, ended_at, outcome: "reported", agent, message: null, note: null, retried: false });

test("a teammate's segments start at its first run on each task, oldest first", () => {
  const tasks = [
    task({ id: "t2", key: "b", title: "B", status: "merged", runs: [run("lyra", "2026-11-30T03:00:00Z", "2026-11-30T03:30:00Z")] as Task["runs"] }),
    task({ id: "t1", key: "a", title: "A", status: "running", runs: [run("lyra", "2026-11-30T01:00:00Z", "2026-11-30T01:10:00Z"), run("lyra", "2026-11-30T04:00:00Z")] as Task["runs"] }),
    task({ id: "t3", key: "c", runs: [run("rex", "2026-11-30T02:00:00Z")] as Task["runs"] }),
  ];
  const marks = segmentsOf("lyra", [{ run: { id: "r1" }, tasks }]);
  assert.deepEqual(marks.map((m) => [m.key, m.at, m.word.word]), [
    ["a", "2026-11-30T01:00:00Z", "在做"],
    ["b", "2026-11-30T03:00:00Z", "完成"],
  ]);
  assert.equal(marks[0].role, "worker");
  assert.equal(marks[0].run_id, "r1");
});

test("an old execution session's runs are not the teammate's segments", () => {
  const tasks = [task({ worker_template: "lyra", assignee: "w-r1-a", runs: [run("w-r1-a", "2026-11-30T01:00:00Z")] as Task["runs"] })];
  assert.deepEqual(segmentsOf("lyra", [{ run: { id: "r1" }, tasks }]), []);
});

test("a review is a segment from where the work last ended", () => {
  const tasks = [task({ id: "t1", status: "reviewing", reviewer: "rex", runs: [run("lyra", "2026-11-30T01:00:00Z", "2026-11-30T02:00:00Z")] as Task["runs"] })];
  const [mark] = segmentsOf("rex", [{ run: { id: "r1" }, tasks }]);
  assert.equal(mark.role, "reviewer");
  assert.equal(mark.at, "2026-11-30T02:00:00Z");
  assert.equal(mark.word.word, "检查");
  assert.equal(segmentAnchor("t1"), "segment-t1");
  assert.equal(segmentAnchor("t1", "start"), "segment-start-t1");
  assert.equal(segmentAnchor("t1", "end"), "segment-end-t1");
});
