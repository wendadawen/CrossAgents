import assert from "node:assert/strict";
import { test } from "node:test";
import type { CheckResult } from "@bindings/CheckResult";
import type { CommandTrace } from "@bindings/CommandTrace";
import type { Task } from "@bindings/Task";
import { checkGroupOutcome, executionOutcome, verificationOutcome } from "./executionOutcome.ts";

const started = { kind: "started", pid: 42, root: { kind: "exited", code: 0 }, tree: "empty", completion: { kind: "finished" } } as const;
const check: CheckResult = { command: "check", execution_id: "execution-1", outcome: started, output: "real output" };
const spec: Task["spec"] = { goal: "test", scope: { allow: [], deny: [] }, interfaces: [], acceptance: ["check"], references: [] };
const report: Task["report"] = {
  summary: "done", checks: [check], diff_stat: null, failure: null, question: null, question_message: null,
  review: null, rework: [], verification: null, verified_sha: "sha", interrupted: false, unchecked: false, forced: null,
  receipt: { sha: "sha", spec, commands: ["check"], reviewer: null, reviewer_fresh: true },
};

test("execution disposition uses completion, root exit and confirmed cleanup, including history", () => {
  assert.equal(executionOutcome(check).kind, "passed");
  assert.equal(executionOutcome({ outcome: { ...started, tree: "terminated" } }).kind, "passed");
  assert.equal(executionOutcome({ outcome: { ...started, root: { kind: "exited", code: 1 } } }).kind, "failed");
  assert.equal(executionOutcome({ outcome: { ...started, root: { kind: "signalled", signal: 9 } } }).kind, "failed");
  assert.equal(executionOutcome({ outcome: { kind: "not_started", phase: "acquire", reason: "lock_timeout" } }).word, "未启动（资源锁超时）");
  assert.equal(executionOutcome({ outcome: { kind: "not_started", phase: "spawn", reason: "cancelled" } }).word, "未启动（已取消）");
  assert.equal(executionOutcome({ outcome: { ...started, completion: { kind: "timed_out", phase: "drain" } } }).kind, "timed_out");
  assert.equal(executionOutcome({ outcome: { ...started, completion: { kind: "cancelled", phase: "running" } } }).kind, "cancelled");
  const cleanup = executionOutcome({ outcome: { ...started, tree: "unknown" } });
  assert.equal(cleanup.kind, "unknown");
  assert.match(cleanup.detail, /退出码 0.*进程清理未确认/);
  assert.equal(executionOutcome({ outcome: { ...started, tree: "inherited" } }).kind, "unknown");
  const history: CommandTrace = {
    agent: "agent", command: "check", execution_id: null, outcome: { kind: "unknown", phase: "unknown", reason: "evidence_unavailable", pid: null },
    duration_ms: null, at: "2026-12-01", checker: true, output_tail: "old output",
  };
  assert.equal(executionOutcome(history).word, "历史结果未知");
  assert.equal(executionOutcome({ ...history, checker: false }).word, "执行结果未知");
  assert.equal(executionOutcome({ ...history, execution_id: "observed" }).word, "执行结果未知");
  assert.equal(executionOutcome({ outcome: undefined }).kind, "unknown");
});

test("verification trusts the Hub's current observation and retains historical execution evidence", () => {
  const task = { report, status: "passed" as const };
  assert.equal(verificationOutcome(task, "current").kind, "passed");
  assert.equal(verificationOutcome(task, "stale").kind, "stale");
  assert.equal(verificationOutcome(task, "unchecked").kind, "unchecked");
  assert.equal(verificationOutcome(task, "unknown").kind, "unknown");
  assert.equal(verificationOutcome(task).kind, "unknown");
  assert.equal(verificationOutcome({ report: { ...report, forced: "accepted manually" } }, "stale").kind, "forced");
  assert.equal(verificationOutcome({ report: { ...report, interrupted: true } }).kind, "interrupted");
  assert.equal(verificationOutcome({ report: { ...report, unchecked: true, checks: [] } }).kind, "unchecked");
  assert.equal(verificationOutcome({ report: { ...report, failure: "verification failed", receipt: null, verified_sha: null, checks: [] } }).detail, "verification failed");
  const failed = { ...check, outcome: { ...started, root: { kind: "exited" as const, code: 2 } } };
  assert.equal(verificationOutcome({ report: { ...report, checks: [failed] } }, "unchecked").kind, "failed");
  const historical = { ...check, execution_id: null, outcome: { kind: "unknown", phase: "unknown", reason: "evidence_unavailable", pid: null } } satisfies CheckResult;
  assert.equal(verificationOutcome({ report: { ...report, receipt: null, checks: [historical] } }, "unknown").kind, "unknown");
  assert.equal(verificationOutcome({ report: { ...report, receipt: null, checks: [], verified_sha: null } }).kind, "unchecked");
  assert.equal(checkGroupOutcome({ checks: [check], expected_commands: [] }).kind, "unchecked");
  assert.equal(checkGroupOutcome({ checks: [check], expected_commands: ["check"] }).kind, "passed");
});
