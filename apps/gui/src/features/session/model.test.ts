import { runHash } from "../../lib/routes.ts";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import type { ApprovalReceipt } from "@bindings/ApprovalReceipt";
import type { Transcript } from "@bindings/Transcript";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import {
  actionCardModel,
  approvalPresentation,
  linkedApprovalTurn,
  byTime,
  clampRailWidth,
  createEpochTracker,
  moderationTurn,
  needsToolDetail,
  selectWorkingTask,
  summarizeProcessSteps,
  turnStopNote,
} from "./model.ts";
import { awaitsLanding, deliveryWord, headWord, linesOf, runWord, terminalRunNote, verificationWord } from "./runModel.ts";
import type { Step } from "../../lib/workGroups.ts";
import type { Note, ToolCall } from "./types.ts";

function makeTurn(partial: Partial<TranscriptTurn> & { message_id: string }): TranscriptTurn {
  return {
    seq: 1,
    started_at: "2026-12-01T10:00:00Z",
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
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" },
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
    depends_on: [],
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
    { kind: "turn" as const, ...makeTurn({ seq: 1, message_id: "m1", started_at: "2026-12-01T10:00:00Z" }) },
    { kind: "notice" as const, id: "n1", seq: 2, at: "2026-12-01T10:02:00Z", level: "warning" as const, message: "warn" },
    { kind: "turn" as const, ...makeTurn({ seq: 3, message_id: "m2", started_at: "2026-12-01T10:05:00Z" }) },
  ];
  const notes: Note[] = [
    { at: "2026-12-01T10:06:00Z", id: "r2", n: 2, title: "Round 2", status: "running", round_id: "r2" },
    { at: "2026-12-01T10:00:00Z", id: "r0", n: 0, title: "Round 0", status: "completed", round_id: "r0" },
    { at: "2026-12-01T10:03:00Z", id: "r1", n: 1, title: "Round 1", status: "running", round_id: "r1" },
  ];
  const merged = byTime(entries, notes);
  assert.deepEqual(
    merged.map((x) => ("kind" in x ? ("message_id" in x ? x.message_id : "id" in x ? x.id : String(x.seq)) : "round_id" in x ? x.round_id : x.id)),
    ["r0", "m1", "n1", "r1", "m2", "r2"],
  );
});

test("byTime keeps the receipt and its execution at independent persisted seq positions", () => {
  const entries = [
    { kind: "receipt" as const, seq: 1, at: "2026-12-01T10:00:00Z", message_id: "old" },
    { kind: "receipt" as const, seq: 2, at: "2026-12-01T10:01:00Z", message_id: "new" },
    { kind: "turn" as const, ...makeTurn({ seq: 3, message_id: "new", started_at: "2026-12-01T10:02:00Z" }) },
    { kind: "turn" as const, ...makeTurn({ seq: 4, message_id: "old", started_at: "2026-12-01T09:59:00Z" }) },
  ];
  assert.deepEqual(byTime(entries, []), entries, "execution order is persisted seq, even when event clocks disagree");
});

test("moderationTurn detects refusal on latest started turn and clears after normal turn", () => {
  const modTurn = makeTurn({
    message_id: "m1",
    started_at: "2026-12-01T10:00:01Z",
    items: [{ type: "error", message: "content moderation blocked this request" }],
  });
  assert.equal(moderationTurn([modTurn], "idle")?.message_id, "m1");

  const okLater = makeTurn({
    message_id: "m2",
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
  assert.equal(turnStopNote(makeTurn({ message_id: "m1", started_at: "2026-12-01T10:00:00Z", stop_reason: "end_turn" })), null);
  const cancelled = turnStopNote(
    makeTurn({ message_id: "m2", started_at: "2026-12-01T10:00:01Z", completed_at: "2026-12-01T10:00:05Z", stop_reason: "cancelled" }),
  );
  assert.equal(cancelled?.text, "本次请求已中断");
  assert.equal(cancelled?.danger, false);

  const errored = turnStopNote(
    makeTurn({ message_id: "m3", started_at: "2026-12-01T10:00:00Z", stop_reason: "interrupted" }),
  );
  assert.equal(errored?.danger, true);
});

test("runWord, headWord, and awaitsLanding reflect run lifecycle states", () => {
  const awaitingLand = makeRun({ status: "completed", delivery: { state: "pending", target: "main", reference: "round", version: "sha", verification: "unverified" } });
  assert.equal(awaitsLanding(awaitingLand), true);
  assert.equal(runWord(awaitingLand).word, "等你");
  assert.equal(headWord(awaitingLand)?.word, "等你");

  const doneLanded = makeRun({
    status: "completed",
    landed: { mode: "merge", by: "person", reference: "abc123", at: "2026-12-01T00:00:00Z" },
    delivery: { state: "merged", target: "main", reference: "abc123", version: "abc123", verification: "stale" },
  });
  assert.equal(awaitsLanding(doneLanded), false);
  assert.equal(runWord(doneLanded).word, "完成");
  assert.equal(headWord(doneLanded), undefined);

  const failed = makeRun({ ...awaitingLand, status: "failed" });
  assert.equal(awaitsLanding(failed), true);
  assert.equal(runWord(failed).word, "失败");
  assert.match(runWord(failed).detail ?? "", /待合并/);
  const pr = makeRun({ ...doneLanded, delivery: { state: "pr_opened", target: "main", reference: "https://example.test/pull/1", version: "sha", verification: "stale" } });
  assert.equal(awaitsLanding(pr), false);
  assert.equal(deliveryWord(pr), "已创建 PR");
  assert.equal(runWord(pr).detail, "已创建 PR");
  assert.equal(verificationWord(pr), "旧版本有检查记录，当前版本未验证");
  assert.equal(awaitsLanding(makeRun({ status: "completed" })), false);

  const cancelled = makeRun({ status: "cancelled" });
  assert.equal(runWord(cancelled).word, "取消");
  assert.equal(headWord(cancelled), undefined);
});

test("a failed request and the round's activity are independent", () => {
  assert.equal(turnStopNote(makeTurn({ message_id: "failed", started_at: "2026-12-01T10:00:00Z", stop_reason: "error" }))?.text, "本次请求失败");
  const run = makeRun({ status: "running" });
  assert.equal(runWord(run, "stalled").word, "卡住");
  assert.equal(headWord(run, "stalled")?.word, "卡住");
  assert.equal(runWord(run, "retrying").word, "待重试");
  assert.equal(runWord(run, "working").word, "在做");
  assert.equal(runWord(run, "waiting_human").word, "等你");
  const task = makeTask({ id: "task", status: "running" });
  assert.equal(linesOf(run, [task], [], { task: "stalled" })[0].word.word, "卡住");
  assert.equal(linesOf(run, [task], [], { task: "retrying" })[0].word.word, "待重试");
  assert.equal(linesOf(run, [task], [], { task: "waiting_human" })[0].word.word, "等你");
  assert.equal(linesOf(run, [task], [], { task: "working" })[0].word.word, "在做");
});

test("linesOf matches assignees strictly by agent.id and builds task detail links", () => {
  const worker = makeAgent({ id: "w-1", name: "alice" });
  const run = makeRun({
    status: "awaiting_approval",
    config: { ...makeRun().config, worker: "" } as Run["config"],
    plan: [
      { key: "p1", title: "Plan step", assignee: "w-1", spec: { goal: "Do X" } } as Run["plan"][number],
      { key: "p2", title: "Name only does not match", assignee: "alice", spec: { goal: "Do Y" } } as Run["plan"][number],
    ],
  });
  const planLines = linesOf(run, [], [worker]);
  assert.equal(planLines.length, 2);
  assert.equal(planLines[0].word.word, "等你");
  assert.equal(planLines[0].who?.id, "w-1");
  assert.equal(planLines[1].who, undefined);

  const task = makeTask({ id: "t-9", runs: [{ agent: "w-1" } as unknown as NonNullable<Task["runs"]>[number]] });
  const taskLines = linesOf(run, [task], [worker]);
  assert.equal(taskLines[0].href, runHash(run, task.id));
  assert.equal(linesOf(run, [task], [worker], undefined, worker.id)[0].href, `#/s/w-1/round/${run.id}/t-9`);
});

const completedTool: ToolLifecycle = { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } };
const refusedTool: ToolLifecycle = { state: "terminal", outcome: { kind: "refused", evidence: { source: "vendor_declined", driver: "codex-native" } } };
const failedTool: ToolLifecycle = { state: "terminal", outcome: { kind: "failed", evidence: { source: "vendor_failed", driver: "codex-native" } } };
const unknownTool: ToolLifecycle = { state: "terminal", outcome: { kind: "unknown", evidence: { source: "turn_ended_without_completion" } } };
const toolKey = (vendor_call_id: string) => ({ agent_id: "agent", session_instance_id: "session", message_id: "turn", vendor_call_id });

test("actionCardModel and needsToolDetail detect slim calls and refusals", () => {
  const slimCall: ToolCall = {
    type: "tool_call",
    tool_call_id: "tc-1",
    title: "spawn",
    kind: "other",
    key: toolKey("tc-1"), lifecycle: completedTool,
    has_detail: true,
  };
  assert.equal(needsToolDetail(slimCall), true);
  assert.equal(needsToolDetail({ ...slimCall, output: "ok" }), false);

  const refusedSpawn: ToolCall = {
    type: "tool_call",
    tool_call_id: "tc-2",
    title: "agent_spawn",
    kind: "other",
    key: toolKey("tc-2"), lifecycle: refusedTool,
    detail: {
      arguments: JSON.stringify({ name: "bob", model: "gpt-5" }),
      error: "conflict: already exists",
      changes: [],
    },
  };
  const card = actionCardModel("agent_spawn", refusedSpawn);
  assert.equal(card.presentation.state, "refused");
  assert.equal(card.what, "想加 bob（gpt-5）");
  assert.equal(card.reason, "conflict: already exists");
  assert.equal(card.hasDetail, true);
  const slimRefused = { ...refusedSpawn, detail: undefined, has_detail: true };
  assert.equal(actionCardModel("agent_spawn", slimRefused).presentation.state, card.presentation.state);
  const successWithSameText = { ...refusedSpawn, lifecycle: completedTool };
  assert.equal(actionCardModel("agent_spawn", successWithSameText).presentation.state, "succeeded");
  const unknownWithSameText = { ...refusedSpawn, key: null, lifecycle: unknownTool };
  assert.equal(actionCardModel("agent_spawn", unknownWithSameText).presentation.state, "unknown");
});

function makeStepTool(kind: string | null, overrides: Partial<ToolCall> = {}): Step {
  return {
    type: "tool_call",
    tool_call_id: "tc",
    title: kind ?? "tool",
    kind,
    key: toolKey("tc"), lifecycle: completedTool,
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
      makeStepTool("execute", { lifecycle: failedTool }),
    ]),
    "跑 2 条命令 · 2s · 1 个失败",
  );
  assert.equal(summarizeProcessSteps([makeStepTool(null), makeStepTool("other")]), "2 步过程");
  assert.equal(summarizeProcessSteps([makeStepTool("fetch")]), "查 1 次");
  assert.equal(summarizeProcessSteps([{ type: "permission", kind: "exec", title: "cargo test", decision: "allow" }]), "1 条历史审批（结果未知）");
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

test("session/rail UX guards: stop in MoreMenu, subtracted rail, merged team permissions, zero profile UI", () => {
  const here = fileURLToPath(new URL(".", import.meta.url));
  const read = (rel: string) => readFileSync(join(here, rel), "utf8");
  const composer = read("./SessionComposer.tsx");
  const moreMenu = read("./SessionMoreMenu.tsx");
  const header = read("./SessionHeader.tsx");
  const runSide = ["RunSidePanel", "RunSideNeeds", "RunSideProgress", "RunSideTasks"].map((file) => read(`./${file}.tsx`)).join("\n");
  const roundSettings = read("./RoundSettings.tsx");
  const teamPanel = read("./TeamPanel.tsx");
  const ctx = read("./ContextUsageButton.tsx");

  assert.equal(composer.includes('aria-label="停止回复"'), true);
  assert.equal(composer.includes("打断 AI 当前这轮输出，保留会话与排队消息（Esc）"), true);
  assert.equal(moreMenu.includes("重启会话进程…"), true);
  assert.equal(moreMenu.includes("重启进程"), true);
  assert.equal(moreMenu.includes("卡死时强停并重置后台进程，同时撤回排队消息"), true);
  assert.equal(moreMenu.includes("<Menu"), true);
  assert.equal(moreMenu.includes("终止团队任务"), true);
  assert.equal(moreMenu.includes("名片"), false);
  assert.equal(header.includes("终止团队任务"), false);
  assert.equal(header.includes("ProfileDialog"), false);
  assert.equal(runSide.includes("终止团队任务"), false);
  assert.equal(runSide.includes("改动与文件"), false);
  assert.equal(runSide.includes("NARROW_TASKS"), false);
  assert.equal(runSide.includes("浏览文件"), false);
  assert.equal(runSide.includes("failedNote"), false);
  assert.equal(roundSettings.includes("PRESETS"), true);
  assert.equal(roundSettings.includes("自定义规则"), false);
  assert.equal(teamPanel.includes("team-members"), true);
  assert.equal(teamPanel.includes("team-permission"), false);
  assert.equal(teamPanel.includes("as unknown as"), false);
  assert.equal(existsSync(join(here, "SingleSessionInspector.tsx")), false);
  assert.equal(existsSync(join(here, "ProfileDialog.tsx")), false);
  assert.equal(ctx.includes("menu pop ctx-menu"), false);
  assert.equal(ctx.includes("menu ${s.ctxMenu}"), true);
  assert.equal(ctx.includes("<Ring pct={0} neutral />"), true);
});

test("createEpochTracker invalidates stale async ops across resetKey bumps", () => {
  const tracker = createEpochTracker();
  const op1 = tracker.current();
  assert.equal(tracker.isCurrent(op1), true);
  tracker.bump();
  assert.equal(tracker.isCurrent(op1), false);
  const op2 = tracker.current();
  assert.equal(tracker.isCurrent(op2), true);
});

test("RoundDivider and SegmentDivider key start/end anchors uniquely while keeping data-segment on start", () => {
  const here = fileURLToPath(new URL(".", import.meta.url));
  const notes = readFileSync(join(here, "ConversationNotes.tsx"), "utf8");
  const item = readFileSync(join(here, "ConversationItem.tsx"), "utf8");

  assert.equal(notes.includes("id: `round-${edge}-${round.id}`"), true);
  assert.equal(notes.includes('edge === "start" ? { "data-segment": segment.id }'), true);
  assert.equal(item.includes('edge: "start"'), true);
  assert.equal(item.includes('edge: "end"'), true);
});


test("approval presentation preserves independent resolution and delivery", () => {
  const key = { agent_id: "agent", session_instance_id: "session", message_id: null, request_id: "request" };
  const base: ApprovalReceipt = { key, resolution: null, delivery: null };
  assert.equal(approvalPresentation(base).label, "等待审批");
  assert.equal(approvalPresentation().label, "审批结果未知（历史记录）");
  for (const [resolution, label] of [
    [{ kind: "allowed", reason: "human", scope: "once" }, "人工允许（本次）"],
    [{ kind: "allowed", reason: "policy", scope: "session" }, "策略允许（本会话）"],
    [{ kind: "denied", reason: "human" }, "人工拒绝"],
    [{ kind: "denied", reason: "policy" }, "策略拒绝"],
    [{ kind: "denied", reason: "expired" }, "审批已到期"],
    [{ kind: "cancelled", reason: "vendor" }, "协议取消"],
    [{ kind: "unknown", reason: "resolution_lost" }, "审批结果未知"],
  ] as const) {
    assert.equal(approvalPresentation({ ...base, resolution }).label, label);
    assert.equal(approvalPresentation({ ...base, resolution }).delivery, "尚无送达证据");
  }
  for (const [evidence, label] of [
    [{ kind: "queued" }, "待送达（允许）"],
    [{ kind: "unknown", reason: "write_unconfirmed" }, "送达情况未知（允许）"],
    [{ kind: "write_failed", reason: "queue_closed" }, "送达失败（允许）"],
    [{ kind: "written" }, "已写入传输（允许）"],
    [{ kind: "acknowledged" }, "已确认送达（允许）"],
  ] as const) {
    const presentation = approvalPresentation({ ...base, delivery: { action: "allow", evidence } });
    assert.equal(presentation.label, "等待审批");
    assert.equal(presentation.tone, "running");
    assert.equal(presentation.delivery, label);
    if (evidence.kind === "unknown" || evidence.kind === "write_failed") assert.ok(presentation.deliveryReason);
  }
});

test("only the exact typed link associates an approval to a tool", () => {
  const key = { agent_id: "agent", session_instance_id: "session", message_id: null, request_id: "request" };
  const receipt: ApprovalReceipt = { key, resolution: null, delivery: null };
  const call = { agent_id: "agent", session_instance_id: "session", message_id: "turn", vendor_call_id: "reused" };
  const entry = { kind: "turn" as const, ...makeTurn({ message_id: "turn", items: [{ type: "tool_call", key: call, tool_call_id: "reused", title: "tool", kind: "execute", lifecycle: { state: "running" } }] }) };
  const transcript = { entries: [entry], active_turn: null } as Transcript;
  const related = { kind: "approval" as const, key };
  assert.equal(linkedApprovalTurn(receipt, null, transcript), undefined);
  assert.equal(linkedApprovalTurn(receipt, { call, related }, transcript), entry);
  assert.equal(linkedApprovalTurn(receipt, { call: { ...call, session_instance_id: "other" }, related }, transcript), undefined);
  assert.equal(linkedApprovalTurn(receipt, { call, related: { ...related, key: { ...key, request_id: "other" } } }, transcript), undefined);
});
