import assert from "node:assert/strict";
import { test } from "node:test";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import {
  actionCardModel,
  awaitsLanding,
  byTime,
  headWord,
  linesOf,
  moderationTurn,
  needsToolDetail,
  runWord,
  selectWorkingTask,
  turnStopNote,
} from "./model.ts";
import type { Note, ToolCall } from "./types.ts";

function makeTurn(partial: Partial<TranscriptTurn> & { message_id: string; sent_at: string }): TranscriptTurn {
  return {
    input: "hi",
    from: null,
    started_at: null,
    completed_at: null,
    stop_reason: null,
    items: [],
    ...partial,
  };
}

function makeRun(partial: Partial<Run> = {}): Run {
  return {
    id: "run-1",
    work_id: "work-1",
    origin_chat_id: null,
    title: "Test run",
    goal: "Goal",
    lead_note: null,
    repo: "/tmp/repo",
    base_branch: "main",
    branch: "ca/run-1",
    planner: "lead-1",
    status: "running",
    created_at: "2026-12-01T00:00:00Z",
    updated_at: "2026-12-01T00:00:00Z",
    plan: [],
    config: {
      team: [],
      worker: "w-1",
      reviewer: null,
      policy: { plan_approval: "auto", land: "manual" } as unknown as Run["config"]["policy"],
    } as unknown as Run["config"],
    landed: null,
    in_place: false,
    nothing_to_land: false,
    note: null,
    ...partial,
  } as Run;
}

function makeTask(partial: Partial<Task> = {}): Task {
  return {
    id: "t-1",
    run_id: "run-1",
    key: "p1",
    title: "Task 1",
    status: "running",
    assignee: "w-1",
    worker_template: null,
    reviewer: null,
    progress: null,
    created_at: "2026-12-01T00:00:00Z",
    updated_at: "2026-12-01T00:00:00Z",
    handoffs: [],
    runs: [],
    report: { checks: [] },
    ...partial,
  } as unknown as Task;
}

function makeAgent(partial: Partial<Agent> = {}): Agent {
  return {
    id: "a-1",
    name: "worker-1",
    name_source: "user",
    plugin: "codex",
    model: "gpt-5",
    cwd: "/tmp/repo",
    status: "idle",
    created_at: "2026-12-01T00:00:00Z",
    updated_at: "2026-12-01T00:00:00Z",
    ...partial,
  } as Agent;
}

test("byTime interleaves notes before matching or later turns in timestamp order", () => {
  const turns = [
    makeTurn({ message_id: "m1", sent_at: "2026-12-01T10:00:00Z" }),
    makeTurn({ message_id: "m2", sent_at: "2026-12-01T10:05:00Z" }),
  ];
  const notes: Note[] = [
    { at: "2026-12-01T10:06:00Z", model: "m-new", from_model: "m-old", effort: null, from_effort: null },
    { at: "2026-12-01T10:00:00Z", model: "m-1", from_model: null, effort: null, from_effort: null },
    { at: "2026-12-01T10:03:00Z", id: "r1", n: 1, title: "Round 1", status: "running", round_id: "r1" },
  ];
  const merged = byTime(turns, notes);
  assert.deepEqual(
    merged.map((x) => ("message_id" in x ? x.message_id : x.at)),
    ["2026-12-01T10:00:00Z", "m1", "2026-12-01T10:03:00Z", "m2", "2026-12-01T10:06:00Z"],
  );
});

test("moderationTurn detects refusal on latest started turn and clears after normal turn", () => {
  const modTurn = makeTurn({
    message_id: "m1",
    sent_at: "2026-12-01T10:00:00Z",
    started_at: "2026-12-01T10:00:01Z",
    items: [{ type: "error", message: "content moderation blocked this request" }],
  });
  assert.equal(moderationTurn([modTurn], "idle")?.message_id, "m1");

  const okLater = makeTurn({
    message_id: "m2",
    sent_at: "2026-12-01T10:01:00Z",
    started_at: "2026-12-01T10:01:01Z",
    items: [{ type: "output", text: "ok", stream: "text" }],
  });
  assert.equal(moderationTurn([modTurn, okLater], "idle"), undefined);
});

test("selectWorkingTask prefers running over reviewing and newer updated_at", () => {
  const picked = selectWorkingTask([
    { task: makeTask({ id: "rev", status: "reviewing", updated_at: "2026-12-01T10:10:00Z" }) },
    { task: makeTask({ id: "run-old", status: "running", updated_at: "2026-12-01T10:01:00Z" }) },
    { task: makeTask({ id: "run-new", status: "running", updated_at: "2026-12-01T10:05:00Z" }) },
  ]);
  assert.equal(picked?.task.id, "run-new");
});

test("turnStopNote returns null on end_turn and danger metadata on failure stops", () => {
  assert.equal(turnStopNote(makeTurn({ message_id: "m1", sent_at: "2026-12-01T10:00:00Z", stop_reason: "end_turn" })), null);
  const cancelled = turnStopNote(
    makeTurn({ message_id: "m2", sent_at: "2026-12-01T10:00:00Z", started_at: "2026-12-01T10:00:01Z", completed_at: "2026-12-01T10:00:05Z", stop_reason: "cancelled" }),
  );
  assert.equal(cancelled?.text, "本轮已中断");
  assert.equal(cancelled?.danger, false);

  const errored = turnStopNote(
    makeTurn({ message_id: "m3", sent_at: "2026-12-01T10:00:00Z", stop_reason: "interrupted" }),
  );
  assert.equal(errored?.danger, true);
});

test("runWord, headWord, and awaitsLanding reflect run lifecycle states", () => {
  const awaitingLand = makeRun({ status: "completed", landed: null, in_place: false, nothing_to_land: false });
  assert.equal(awaitsLanding(awaitingLand), true);
  assert.equal(runWord(awaitingLand).word, "等你");
  assert.equal(headWord(awaitingLand)?.word, "等你");

  const doneLanded = makeRun({
    status: "completed",
    landed: { mode: "merge", by: "person", reference: "abc123", at: "2026-12-01T00:00:00Z" },
  });
  assert.equal(awaitsLanding(doneLanded), false);
  assert.equal(runWord(doneLanded).word, "完成");
  assert.equal(headWord(doneLanded), undefined);

  const cancelled = makeRun({ status: "cancelled" });
  assert.equal(runWord(cancelled).word, "取消");
  assert.equal(headWord(cancelled), undefined);
});

test("linesOf builds task segment links and falls back to planned tasks before start", () => {
  const worker = makeAgent({ id: "w-1", name: "alice" });
  const run = makeRun({
    status: "awaiting_approval",
    plan: [{ key: "p1", title: "Plan step", assignee: "alice", spec: { goal: "Do X" } } as Run["plan"][number]],
  });
  const planLines = linesOf(run, [], [worker]);
  assert.equal(planLines.length, 1);
  assert.equal(planLines[0].word.word, "等你");
  assert.equal(planLines[0].who?.id, "w-1");

  const task = makeTask({ id: "t-9", runs: [{ agent: "w-1" } as unknown as NonNullable<Task["runs"]>[number]] });
  const taskLines = linesOf(run, [task], [worker]);
  assert.equal(taskLines[0].href, "#/s/w-1/segment/t-9");
});

test("actionCardModel and needsToolDetail detect slim calls and refusals", () => {
  const slimCall: ToolCall = {
    type: "tool_call",
    tool_call_id: "tc-1",
    title: "spawn",
    kind: "other",
    status: "completed",
    has_detail: true,
  };
  assert.equal(needsToolDetail(slimCall), true);
  assert.equal(needsToolDetail({ ...slimCall, output: "ok" }), false);

  const refusedSpawn: ToolCall = {
    type: "tool_call",
    tool_call_id: "tc-2",
    title: "agent_spawn",
    kind: "other",
    status: "failed",
    detail: {
      arguments: JSON.stringify({ name: "bob", model: "gpt-5" }),
      error: "conflict: already exists",
    } as ToolCall["detail"],
  };
  const card = actionCardModel("agent_spawn", refusedSpawn);
  assert.equal(card.refused, true);
  assert.equal(card.what, "想加 bob（gpt-5）");
  assert.equal(card.reason, "already exists");
  assert.equal(card.hasDetail, true);
});
