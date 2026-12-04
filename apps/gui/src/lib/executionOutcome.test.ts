import assert from "node:assert/strict";
import { test } from "node:test";
import type { CheckResult } from "@bindings/CheckResult";
import type { CommandTrace } from "@bindings/CommandTrace";
import type { Task } from "@bindings/Task";
import { checkGroupOutcome, commandTraceOutcome, executionOutcome, mcpLifecycleOutcome, verificationOutcome } from "./executionOutcome.ts";

const started = { kind: "started", pid: 42, root: { kind: "exited", code: 0 }, tree: "empty", completion: { kind: "finished" } } as const;
const check: CheckResult = { command: "check", execution_id: "execution-1", outcome: started, output: "real output" };
const spec: Task["spec"] = { goal: "test", scope: { allow: [], deny: [] }, interfaces: [], acceptance: ["check"], references: [] };
const report: Task["report"] = {
  summary: "done", checks: [check], diff_stat: null, failure: null, question: null, question_message: null,
  review: null, rework: [], verification: null, verified_sha: "sha", interrupted: false, unchecked: false, forced: null,
  receipt: { sha: "sha", spec, commands: ["check"], reviewer: null, reviewer_fresh: true },
};

test("MCP request and actual handler execution retain independent outcomes", () => {
  assert.equal(mcpLifecycleOutcome({ state: "pending" }, "request").word, "请求待处理");
  assert.equal(mcpLifecycleOutcome({ state: "running" }, "execution").word, "执行中");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "refused", evidence: { source: "mcp_admission_denied" } } }, "request").word, "请求已拒绝");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "failed", evidence: { source: "mcp_result", reason: "tool_failed" } } }, "execution").word, "执行失败");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "cancelled", evidence: { source: "mcp_execution_cancelled" } } }, "execution").word, "执行已取消");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "unknown", evidence: { source: "mcp_transport_lost" } } }, "request").kind, "unknown");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "succeeded", evidence: { source: "mcp_result" } } }, "execution").word, "执行成功");
  assert.equal(mcpLifecycleOutcome({ state: "terminal", outcome: { kind: "unknown", evidence: { source: "legacy_missing_evidence" } } }, "request").word, "历史请求结果未知");
});

test("command history preserves vendor lifecycle without claiming acceptance", () => {
  const vendor = { kind: "vendor_tool", key: { agent_id: "agent", session_instance_id: "instance", message_id: "turn", vendor_call_id: "call" } } as const;
  assert.equal(commandTraceOutcome({ ...vendor, lifecycle: { state: "pending" } }).kind, "pending");
  assert.equal(commandTraceOutcome({ ...vendor, lifecycle: { state: "running" } }).kind, "running");
  assert.equal(commandTraceOutcome({ ...vendor, lifecycle: { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } } }).kind, "succeeded");
  const failed = commandTraceOutcome({ ...vendor, lifecycle: { state: "terminal", outcome: { kind: "failed", evidence: { source: "vendor_exit", driver: "codex-native", code: 7 } } } });
  assert.equal(failed.kind, "failed");
  assert.match(failed.detail, /退出码 7/);
  assert.equal(commandTraceOutcome({ ...vendor, lifecycle: { state: "terminal", outcome: { kind: "unknown", evidence: { source: "turn_ended_without_completion" } } } }).word, "结果未知");
});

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
    agent: "agent", command: "check", evidence: { kind: "unknown", checker: true },
    duration_ms: null, at: "2026-12-01", output_tail: "old output",
  };
  assert.equal(commandTraceOutcome(history.evidence).word, "历史结果未知");
  assert.equal(commandTraceOutcome({ kind: "unknown", checker: false }).detail, "缺少厂商工具证据");
  assert.equal(commandTraceOutcome({ kind: "local_executor", execution_id: "observed", outcome: { kind: "unknown", phase: "unknown", reason: "evidence_unavailable", pid: null } }).word, "执行结果未知");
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
