import { toolPresentation } from "./toolcall.ts";
import type { CheckResult } from "@bindings/CheckResult";
import type { CommandTraceEvidence } from "@bindings/CommandTraceEvidence";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { CheckTrace } from "@bindings/CheckTrace";
import type { ExecutionOutcome } from "@bindings/ExecutionOutcome";
import type { NotStartedReason } from "@bindings/NotStartedReason";
import type { UnknownReason } from "@bindings/UnknownReason";
import type { ExecutionPhase } from "@bindings/ExecutionPhase";
import type { Task } from "@bindings/Task";

type Tone = "ok" | "warn" | "danger";
type ExecutionKind = "passed" | "failed" | "not_started" | "cancelled" | "timed_out" | "unknown";
type CommandKind = ExecutionKind | "pending" | "running" | "succeeded" | "refused";
type VerificationKind = ExecutionKind | "forced" | "stale" | "unchecked" | "interrupted";
type Projection<K> = { kind: K; word: string; tone: Tone; detail: string };

const result = <K extends string>(kind: K, word: string, tone: Tone, detail = word): Projection<K> =>
  ({ kind, word, tone, detail });

const NOT_STARTED_REASON: Record<NotStartedReason, string> = {
  invalid_request: "请求无效", resolution_failure: "环境解析失败", missing_program: "启动路径不存在",
  lock_timeout: "资源锁超时", cancelled: "已取消", resource_io: "资源读写失败", nesting: "资源嵌套无效",
  spawn_failure: "启动失败", supervision_failure: "进程监管失败",
};
const UNKNOWN_REASON: Record<UnknownReason, string> = {
  spawn_supervision: "启动监管异常", publish_failure: "执行记录失败", wait_failure: "等待进程失败",
  output_failure: "输出读取失败", exit_status_unknown: "退出状态未知", tree_failure: "进程清理未确认", evidence_unavailable: "缺少执行证据",
};
const PHASE: Record<ExecutionPhase, string> = {
  resolve: "解析环境", acquire: "获取资源", spawn: "启动", running: "执行中", drain: "收集输出", unknown: "阶段未知",
};

/** The same success predicate as the executor: root exit zero, finished, and confirmed tree cleanup. */
type ExecutionEvidence = { outcome: ExecutionOutcome | undefined } & Partial<Pick<CheckResult, "execution_id">>;

export function executionOutcome({ outcome, execution_id }: ExecutionEvidence): Projection<ExecutionKind> {
  if (!outcome || outcome.kind === "unknown") {
    if (!outcome || outcome.reason === "evidence_unavailable") {
      const word = !execution_id ? "历史结果未知" : "执行结果未知";
      return result("unknown", word, "warn", "缺少执行证据");
    }
    return result("unknown", "执行结果未知", "warn", `${PHASE[outcome.phase]} · ${UNKNOWN_REASON[outcome.reason]}`);
  }
  if (outcome.kind === "not_started") {
    const reason = NOT_STARTED_REASON[outcome.reason];
    return result("not_started", `未启动（${reason}）`, "warn", `${PHASE[outcome.phase]} · ${reason}`);
  }

  const { root, completion, tree } = outcome;
  const rootDetail = root.kind === "exited" ? `退出码 ${root.code}` : root.kind === "signalled" ? `信号 ${root.signal}` : "退出状态未知";
  const cleanupUnknown = tree === "unknown" || tree === "inherited";
  const detail = cleanupUnknown ? `${rootDetail} · 进程清理未确认` : rootDetail;
  if (completion.kind === "timed_out") return result("timed_out", "执行超时", "danger", `${PHASE[completion.phase]} · ${detail}`);
  if (completion.kind === "cancelled") return result("cancelled", "执行已取消", "warn", `${PHASE[completion.phase]} · ${detail}`);
  if (cleanupUnknown) return result("unknown", "进程清理未确认", "warn", completion.kind === "unknown" ? `${detail} · ${UNKNOWN_REASON[completion.reason]}` : detail);
  if (completion.kind === "unknown") return result("unknown", "执行结果未知", "warn", `${detail} · ${UNKNOWN_REASON[completion.reason]}`);
  if (root.kind === "unknown") return result("unknown", "执行结果未知", "warn", detail);
  return root.kind === "exited" && root.code === 0 ? result("passed", "通过", "ok", detail) : result("failed", "失败", "danger", detail);
}

/** Project command history from its own authority, using the same vendor labels as tool cards. */
export function commandTraceOutcome(evidence: CommandTraceEvidence): Projection<CommandKind> {
  switch (evidence.kind) {
    case "local_executor":
      return executionOutcome(evidence);
    case "unknown":
      return result("unknown", "历史结果未知", "warn", evidence.checker ? "缺少本地执行证据" : "缺少厂商工具证据");
    case "vendor_tool": {
      const view = toolPresentation({ key: evidence.key, lifecycle: evidence.lifecycle });
      const detail = view.state === "failed" && view.exitCode !== undefined
        ? `厂商工具 · 退出码 ${view.exitCode}`
        : `厂商工具 · ${view.label}`;
      return result(view.state, view.label, view.tone === "running" ? "warn" : view.tone, detail);
    }
  }
}

/** MCP has separate request and handler outcomes. Neither is a vendor or local process exit. */
export function mcpLifecycleOutcome(lifecycle: ToolLifecycle, phase: "request" | "execution") {
  const label = phase === "request" ? "请求" : "执行";
  if (lifecycle.state === "pending") return result("pending", phase === "request" ? "请求待处理" : "等待执行", "warn");
  if (lifecycle.state === "running") return result("running", `${label}中`, "warn");
  switch (lifecycle.outcome.kind) {
    case "succeeded": return result("succeeded", `${label}成功`, "ok");
    case "failed": return result("failed", `${label}失败`, "danger");
    case "refused": return result("refused", `${label}已拒绝`, "danger");
    case "cancelled": return result("cancelled", `${label}已取消`, "warn");
    case "unknown":
      return result("unknown", lifecycle.outcome.evidence.source === "legacy_missing_evidence"
        ? `历史${label}结果未知` : `${label}结果未知`, "warn");
  }
}

/** Check attempts (including history) require coverage of the complete declaration. */
export function checkGroupOutcome({ checks, expected_commands }: Pick<CheckTrace, "checks" | "expected_commands">): Projection<ExecutionKind | "unchecked"> {
  const projections = checks.map(executionOutcome);
  const failure = projections.find(check => check.kind !== "passed");
  if (failure) return result(failure.kind, failure.kind === "failed" ? "验收未过" : failure.word, failure.tone, failure.detail);
  if (!expected_commands.length || expected_commands.length !== checks.length || expected_commands.some((command, i) => command !== checks[i].command))
    return result("unchecked", "验收未完成", "warn");
  return result("passed", "检查通过", "ok");
}

export type VerificationTask = Partial<Pick<Task, "report" | "spec" | "reviewer_template" | "reviewer_fresh" | "status">>;

// The same specification can have different object key order in a JSON schema.
function sameValue(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const left = Object.entries(a).filter(([, v]) => v !== undefined);
  const right = Object.entries(b).filter(([, v]) => v !== undefined);
  return left.length === right.length && left.every(([key, value]) => Object.hasOwn(b, key) && sameValue(value, (b as Record<string, unknown>)[key]));
}

/** A task receipt covers its checked commit, specification and complete effective command list. */
export function verificationOutcome(task: VerificationTask): Projection<VerificationKind> {
  const report = task.report;
  if (!report) return result("unchecked", "待检查", "warn");
  if (report.forced) return result("forced", "强制验收", "warn", report.forced);
  if (report.interrupted) return result("interrupted", "验收中断", "warn");
  if (report.unchecked) return result("unchecked", task.status === "merged" ? "未验收" : "未验 · 待接收", "warn");
  const receipt = report.receipt;
  if (receipt && (
    !receipt.sha || report.verified_sha !== receipt.sha ||
    (report.merged_sha && report.merged_sha !== receipt.sha) ||
    (task.spec && !sameValue(task.spec, receipt.spec)) ||
    (task.reviewer_template && receipt.reviewer !== task.reviewer_template) ||
    (task.reviewer_fresh !== undefined && receipt.reviewer_fresh !== task.reviewer_fresh)
  )) return result("stale", "验收已过期", "warn");
  const group = checkGroupOutcome({ checks: report.checks, expected_commands: receipt?.commands ?? [] });
  if (group.kind !== "passed" && group.kind !== "unchecked") return group;
  if (report.failure) return result("unchecked", "验收未完成", "warn", report.failure);
  if (!receipt) {
    if (report.verified_sha || report.checks.length) return result("stale", "验收凭据缺失", "warn");
    return report.summary ? result("unchecked", "未验收", "warn") : result("unchecked", "待检查", "warn");
  }
  if (group.kind !== "passed") return group;
  return result("passed", group.word, group.tone, receipt.sha);
}
