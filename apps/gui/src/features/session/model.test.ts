import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import {
  actionCardModel,
  byTime,
  clampRailWidth,
  formatInspectorPath,
  moderationTurn,
  needsToolDetail,
  selectWorkingTask,
  summarizeProcessSteps,
  summarizeSessionChanges,
  turnStopNote,
} from "./model.ts";
import { awaitsLanding, headWord, linesOf, runWord, summarizeRunDiff, terminalRunNote } from "./runModel.ts";
import type { Step } from "../../lib/workGroups.ts";
import type { Note, ToolCall } from "./types.ts";

function makeTurn(partial: Partial<TranscriptTurn> & { message_id: string; sent_at: string }): TranscriptTurn {
  return {
    seq: 1,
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

test("byTime interleaves notes before matching or later timeline entries in timestamp order", () => {
  const entries = [
    { kind: "turn" as const, ...makeTurn({ seq: 1, message_id: "m1", sent_at: "2026-12-01T10:00:00Z" }) },
    { kind: "notice" as const, id: "n1", seq: 2, at: "2026-12-01T10:02:00Z", level: "warning" as const, message: "warn" },
    { kind: "turn" as const, ...makeTurn({ seq: 3, message_id: "m2", sent_at: "2026-12-01T10:05:00Z" }) },
  ];
  const notes: Note[] = [
    { at: "2026-12-01T10:06:00Z", id: "r2", n: 2, title: "Round 2", status: "running", round_id: "r2" },
    { at: "2026-12-01T10:00:00Z", id: "r0", n: 0, title: "Round 0", status: "completed", round_id: "r0" },
    { at: "2026-12-01T10:03:00Z", id: "r1", n: 1, title: "Round 1", status: "running", round_id: "r1" },
  ];
  const merged = byTime(entries, notes);
  assert.deepEqual(
    merged.map((x) => ("kind" in x ? (x.kind === "turn" ? x.message_id : x.id) : "round_id" in x ? x.round_id : x.id)),
    ["r0", "m1", "n1", "r1", "m2", "r2"],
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

function makeStepTool(kind: string | null, overrides: Partial<ToolCall> = {}): Step {
  return {
    type: "tool_call",
    tool_call_id: "tc",
    title: kind ?? "tool",
    kind,
    status: "completed",
    ...overrides,
  };
}

test("summarizeProcessSteps builds Cursor-style summaries across reasoning, reads, edits, commands, searches, and errors", () => {
  assert.equal(summarizeProcessSteps([]), "过程");
  assert.equal(summarizeProcessSteps([{ type: "output", stream: "thought", text: "hmm" }]), "思考");
  assert.equal(
    summarizeProcessSteps([{ type: "output", stream: "thought", text: "hmm" }], { durationMs: 4200 }),
    "思考 4s",
  );
  assert.equal(
    summarizeProcessSteps([
      { type: "output", stream: "thought", text: "plan" },
      makeStepTool("read"),
      makeStepTool("read"),
      makeStepTool("read"),
      makeStepTool("edit"),
      makeStepTool("delete"),
      makeStepTool("execute"),
      makeStepTool("search"),
    ], { durationMs: 4000 }),
    "思考 4s · 读 3 个文件 · 改 2 个文件 · 跑 1 条命令 · 查 1 次",
  );
  assert.equal(
    summarizeProcessSteps([
      makeStepTool("execute", { detail: { duration_ms: 2400, changes: [] } }),
      makeStepTool("execute", { status: "failed" }),
    ]),
    "跑 2 条命令 · 2s · 1 个失败",
  );
  assert.equal(summarizeProcessSteps([makeStepTool(null), makeStepTool("other")]), "2 步过程");
  assert.equal(summarizeProcessSteps([makeStepTool("fetch")]), "查 1 次");
  assert.equal(summarizeProcessSteps([{ type: "permission", kind: "exec", title: "cargo test", decision: "allow" }]), "1 次授权");
});

test("formatInspectorPath normalizes Windows and Unix home paths cleanly", () => {
  assert.deepEqual(formatInspectorPath("C:\\Users\\alice\\code\\CrossAgents\\"), {
    name: "CrossAgents",
    parent: "~/code",
    full: "~/code/CrossAgents",
  });
  assert.deepEqual(formatInspectorPath("/Users/alice/CrossAgents"), {
    name: "CrossAgents",
    parent: "~",
    full: "~/CrossAgents",
  });
  assert.deepEqual(formatInspectorPath("C:\\work\\app"), {
    name: "app",
    parent: "C:/work",
    full: "C:/work/app",
  });
});

test("summarizeSessionChanges aggregates per-file diffs with newest turn link first", () => {
  const turns = [
    makeTurn({
      message_id: "t1",
      sent_at: "2026-12-01T10:00:00Z",
      diff: {
        source: "driver",
        added: 10,
        removed: 2,
        files: [
          { path: "src/a.ts", added: 8, removed: 1 },
          { path: "src/b.ts", added: 2, removed: 1 },
        ],
      },
    }),
    makeTurn({
      message_id: "t2",
      sent_at: "2026-12-01T10:01:00Z",
      diff: {
        source: "driver",
        added: 5,
        removed: 0,
        files: [{ path: "src/a.ts", added: 5, removed: 0 }],
      },
    }),
  ];
  const summary = summarizeSessionChanges(turns);
  assert.equal(summary.totalAdded, 15);
  assert.equal(summary.totalRemoved, 2);
  assert.deepEqual(summary.files, [
    { path: "src/a.ts", name: "a.ts", added: 13, removed: 1, turnId: "t2" },
    { path: "src/b.ts", name: "b.ts", added: 2, removed: 1, turnId: "t1" },
  ]);
});

test("summarizeRunDiff reports repo and diff readiness for team runs", () => {
  const run = makeRun({ in_place: false, nothing_to_land: false, status: "running" });
  const t1 = makeTask({ id: "t1", status: "merged" });
  assert.deepEqual(summarizeRunDiff(run, [t1]), {
    hasRepo: true,
    hasDiff: true,
    changedTaskCount: 1,
    mergedCount: 1,
  });
  const inPlace = makeRun({ in_place: true, repo: "/tmp/repo" });
  assert.deepEqual(summarizeRunDiff(inPlace, []), {
    hasRepo: true,
    hasDiff: false,
    changedTaskCount: 0,
    mergedCount: 0,
  });
});

test("clampRailWidth keeps rail between 220px and 520px and within 55% of pane", () => {
  assert.equal(clampRailWidth(120, 1200), 220);
  assert.equal(clampRailWidth(640, 1200), 520);
  assert.equal(clampRailWidth(480, 700), 385);
  assert.equal(clampRailWidth(340, 1000), 340);
});

test("terminalRunNote localizes cancelled runs and surfaces failure notes without leaking into 等你", () => {
  assert.equal(terminalRunNote(makeRun({ status: "cancelled", note: "cancelled" })), "本轮已取消");
  assert.equal(terminalRunNote(makeRun({ status: "cancelled", note: null })), "本轮已取消");
  assert.equal(terminalRunNote(makeRun({ status: "failed", note: "构建失败" })), "构建失败");
  assert.equal(terminalRunNote(makeRun({ status: "running", note: null })), undefined);
});

test("session/rail v0.4.1 UX guards: stop disambiguation, ctx-menu fix, presets, and rail controls", () => {
  const here = fileURLToPath(new URL(".", import.meta.url));
  const read = (rel: string) => readFileSync(join(here, rel), "utf8");
  const composer = read("../../views/SessionComposer.tsx");
  const moreMenu = read("./SessionMoreMenu.tsx");
  const runSide = read("./RunSidePanel.tsx");
  const roundSettings = read("./RoundSettings.tsx");
  const ctx = read("../../contextusage.tsx");

  assert.equal(composer.includes('aria-label="停止回复"'), true);
  assert.equal(composer.includes("打断 AI 当前这轮输出，保留会话与排队消息（Esc）"), true);
  assert.equal(moreMenu.includes("重启会话进程…"), true);
  assert.equal(moreMenu.includes("重启进程"), true);
  assert.equal(moreMenu.includes("卡死时强停并重置后台进程，同时撤回排队消息"), true);
  assert.equal(moreMenu.includes("more-menu"), true);
  assert.equal(runSide.includes("终止团队任务"), true);
  assert.equal(runSide.includes("浏览文件"), false);
  assert.equal(runSide.includes("failedNote"), false);
  assert.equal(roundSettings.includes("PRESETS"), true);
  assert.equal(roundSettings.includes("自定义规则"), true);
  assert.equal(ctx.includes("menu pop ctx-menu"), false);
  assert.equal(ctx.includes("menu ctx-menu"), true);
  assert.equal(ctx.includes("<Ring pct={0} neutral />"), true);
});
