import type { ApprovalReceipt } from "@bindings/ApprovalReceipt";
import type { ApprovalResolution } from "@bindings/ApprovalResolution";
import type { ProtocolToolCallLink } from "@bindings/ProtocolToolCallLink";
import type { Transcript } from "@bindings/Transcript";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { isModerationError } from "../../lib/moderation.ts";
import { taskState } from "../../lib/taskState.ts";
import { range } from "../../lib/time.ts";
import { fields, plainText, toolError, toolPresentation, toolSucceeded, toolCallNeedsDetail, sameToolKey } from "../../lib/toolcall.ts";
import { entryAt, sameApprovalKey, turnsOf } from "../../lib/transcriptFold.ts";
import { type ActionTool, type Step } from "../../lib/workGroups.ts";
import type { Note, ToolCall } from "./types.ts";

export { sessionScroll } from "./scrollMemory.ts";

export const HISTORY_PAGE = 50;

/** Independently display the owner's decision and the actual transport evidence. */
function approvalDecision(resolution: ApprovalResolution | null) {
  if (!resolution) return { label: "等待审批", tone: "running" } as const;
  switch (resolution.kind) {
    case "allowed":
      return { label: `${resolution.reason === "human" ? "人工" : "策略"}允许（${resolution.scope === "once" ? "本次" : "本会话"}）`, tone: "ok" } as const;
    case "denied": {
      const labels = {
        human: "人工拒绝", policy: "策略拒绝", expired: "审批已到期",
        dismissed: "关闭审批，已拒绝", recovery_unavailable: "恢复时拒绝", store_failed: "存储失败，已拒绝", disconnected: "连接断开，已拒绝",
      };
      return { label: labels[resolution.reason], tone: "danger" } as const;
    }
    case "cancelled": {
      const labels = { human: "人工取消", vendor: "协议取消", session_ended: "会话结束，审批取消", disconnected: "连接断开，审批取消" };
      return { label: labels[resolution.reason], tone: "warn" } as const;
    }
    case "unknown":
      return { label: resolution.reason === "legacy_missing_evidence" ? "审批结果未知（历史记录）" : "审批结果未知", tone: "warn" } as const;
  }
}

export function approvalPresentation(receipt?: ApprovalReceipt): { label: string; tone: "ok" | "danger" | "warn" | "running"; delivery: string; deliveryReason?: string } {
  const decision = receipt ? approvalDecision(receipt.resolution) : { label: "审批结果未知（历史记录）", tone: "warn" } as const;
  const delivery = receipt?.delivery;
  if (!delivery) return { ...decision, delivery: "尚无送达证据" };
  const actions = { allow: "允许", allow_for_session: "本会话允许", deny: "拒绝", cancel: "取消" };
  const evidence = { queued: "待送达", unknown: "送达情况未知", write_failed: "送达失败", written: "已写入传输", acknowledged: "已确认送达" };
  const label = `${evidence[delivery.evidence.kind]}（${actions[delivery.action]}）`;
  if (delivery.evidence.kind === "write_failed") {
    const reasons = { queue_closed: "发送队列已关闭", disconnected_before_write: "写入前连接断开", transport_rejected: "传输端拒绝" };
    return { ...decision, delivery: label, deliveryReason: reasons[delivery.evidence.reason] };
  }
  if (delivery.evidence.kind === "unknown") {
    const reasons = { disconnected: "连接断开", write_unconfirmed: "写入未经确认", transport_lost: "传输状态丢失", recovery: "恢复时无送达证据" };
    return { ...decision, delivery: label, deliveryReason: reasons[delivery.evidence.reason] };
  }
  return { ...decision, delivery: label };
}

/** A link remains exact even if another turn or session reused the vendor call id. */
export function linkedApprovalTurn(receipt: ApprovalReceipt, link: ProtocolToolCallLink | null, transcript: Transcript) {
  if (!link || link.related.kind !== "approval" || !sameApprovalKey(link.related.key, receipt.key)) return undefined;
  return turnsOf(transcript).find(turn => turn.message_id === link.call.message_id &&
    turn.items.some(item => item.type === "tool_call" && sameToolKey(item.key, link.call)));
}

const STOP_TEXT: Record<string, string> = {
  cancelled: "本次请求已中断",
  error: "本次请求失败",
  max_tokens: "达到输出上限",
  max_turn_requests: "达到请求次数上限",
  refusal: "agent 拒绝了这次请求",
  interrupted: "本次请求随上一个 hub 中断，结果未知，未自动重跑",
};

/**
 * The latest started turn, when it failed because the gateway's content moderation refused the
 * context: its error item says so, or the agent's own error does while it is in error.
 */
export function moderationTurn(
  turns: TranscriptTurn[],
  status: Agent["status"],
  error?: string,
): TranscriptTurn | undefined {
  const last = turns.at(-1);
  if (!last) return undefined;
  const fromItems = last.items.some((item) => item.type === "error" && isModerationError(item.message));
  return fromItems || (status === "error" && isModerationError(error)) ? last : undefined;
}

/** Which of a session's active tasks it is on now: running, then review / verification, then the rest. */
function rankTask(status: Task["status"]): number {
  return status === "running" ? 0 : status === "reviewing" || status === "verifying" ? 1 : 2;
}

/** Picks the primary active task this session is currently working on. */
export function selectWorkingTask<T extends { task: Task }>(tasks: T[]): T | undefined {
  return tasks
    .filter(({ task }) => taskState(task).bucket === "active")
    .sort((a, b) => rankTask(a.task.status) - rankTask(b.task.status) || b.task.updated_at.localeCompare(a.task.updated_at))[0];
}

/** Every handoff of the tasks in `runs` (the ones a lead leads): orchestration lines in its conversation. */
export function handoffsOf(runs: RunDetail[]): Handoff[] {
  return runs.flatMap((d) => d.tasks.flatMap((t) => t.handoffs));
}

/**
 * Timeline entries and run-level annotations in chronological order (annotations at or before an
 * entry's timestamp sit ahead of it, while the server-ordered `entries` preserve exact `seq` order).
 */
export function byTime(entries: readonly TimelineEntry[], notes: Note[]): (TimelineEntry | Note)[] {
  const sorted = notes.slice().sort((a, b) => a.at.localeCompare(b.at));
  const out: (TimelineEntry | Note)[] = [];
  let i = 0;
  for (const entry of entries) {
    const at = entryAt(entry);
    while (i < sorted.length && sorted[i].at <= at) out.push(sorted[i++]);
    out.push(entry);
  }
  return out.concat(sorted.slice(i));
}

/** Footer description when a finished turn did not end normally (`stop_reason !== "end_turn"`). */
export function turnStopNote(turn: TranscriptTurn): { text: string; danger: boolean; title: string } | null {
  const reason = turn.stop_reason && turn.stop_reason !== "end_turn" ? turn.stop_reason : null;
  if (!reason) return null;
  const start = turn.started_at;
  return {
    text: STOP_TEXT[reason] ?? reason,
    danger: reason === "error" || reason === "interrupted",
    title: range(start, turn.completed_at ?? undefined),
  };
}

function formatShortSeconds(ms: number): string {
  if (ms < 1000) return "<1s";
  const sec = Math.round(ms / 1000);
  if (sec < 60) return `${sec}s`;
  const min = Math.floor(sec / 60);
  const rem = sec % 60;
  return rem ? `${min}m ${rem}s` : `${min}m`;
}

/**
 * Summarizes a collapsed process block (reasoning + tool calls + permissions) into a
 * concise Cursor-style one-liner, e.g. `思考 4s · 读 3 个文件 · 改 2 个文件 · 跑 1 条命令`.
 */
export function summarizeProcessSteps(steps: Step[], options?: { durationMs?: number }): string {
  if (!steps.length) return "过程";

  let thoughts = 0;
  let reads = 0;
  let edits = 0;
  let commands = 0;
  let searches = 0;
  let others = 0;
  let permissions = 0;
  const outcomes = new Map<string, number>();
  let toolDurationMs = 0;

  for (const step of steps) {
    if (step.type === "output") {
      thoughts++;
      continue;
    }
    if (step.type === "permission") {
      permissions++;
      continue;
    }
    const presentation = toolPresentation(step);
    if (presentation.state !== "succeeded" && presentation.tone !== "running") {
      outcomes.set(presentation.label, (outcomes.get(presentation.label) ?? 0) + 1);
    }
    if (typeof step.detail?.duration_ms === "number" && step.detail.duration_ms > 0) {
      toolDurationMs += step.detail.duration_ms;
    }
    switch (step.kind) {
      case "read":
        reads++;
        break;
      case "edit":
      case "delete":
      case "move":
        edits++;
        break;
      case "execute":
        commands++;
        break;
      case "search":
      case "fetch":
        searches++;
        break;
      case "think":
        thoughts++;
        break;
      default:
        others++;
        break;
    }
  }

  const explicitDurationMs = typeof options?.durationMs === "number" && options.durationMs > 0 ? options.durationMs : 0;
  const parts: string[] = [];

  if (thoughts > 0) {
    if (explicitDurationMs > 0) parts.push(`思考 ${formatShortSeconds(explicitDurationMs)}`);
    else if (reads + edits + commands + searches + others === 0) parts.push(thoughts > 1 ? `思考 ${thoughts} 段` : "思考");
    else parts.push("思考");
  }
  if (reads > 0) parts.push(`读 ${reads} 个文件`);
  if (edits > 0) parts.push(`改 ${edits} 个文件`);
  if (commands > 0) parts.push(`跑 ${commands} 条命令`);
  if (searches > 0) parts.push(`查 ${searches} 次`);

  if (parts.length > 0 && others > 0) parts.push(`${others} 次工具`);
  if (permissions > 0) parts.push(`${permissions} 条历史审批（结果未知）`);

  if (parts.length > 0) {
    if (explicitDurationMs >= 1000 && thoughts === 0) {
      parts.push(formatShortSeconds(explicitDurationMs));
    } else if (toolDurationMs >= 1000 && explicitDurationMs === 0) {
      parts.push(formatShortSeconds(toolDurationMs));
    }
  } else {
    parts.push(`${steps.length} 步过程`);
    if (explicitDurationMs >= 1000) parts.push(formatShortSeconds(explicitDurationMs));
    else if (toolDurationMs >= 1000) parts.push(formatShortSeconds(toolDurationMs));
  }

  for (const [label, count] of outcomes) parts.push(`${count} 个${label}`);
  return parts.join(" · ");
}

export const needsToolDetail = toolCallNeedsDetail;

const RAIL_WIDTH_MIN = 220;
const RAIL_WIDTH_MAX = 520;

/** Clamps rail width to `220..520` px and at most 55% of the pane so conversation keeps room. */
export function clampRailWidth(v: number, paneWidth: number): number {
  const maxByPane = paneWidth > 0 ? Math.max(RAIL_WIDTH_MIN, Math.min(RAIL_WIDTH_MAX, paneWidth * 0.55)) : RAIL_WIDTH_MAX;
  return Math.round(Math.min(maxByPane, Math.max(RAIL_WIDTH_MIN, v)));
}

/** Tracks an incrementing epoch so stale async completions after a reset/switch are ignored. */
export function createEpochTracker() {
  let epoch = 0;
  return {
    current: () => epoch,
    bump: () => ++epoch,
    isCurrent: (captured: number) => epoch === captured,
  };
}

/** Pure presentation model for an ActionCard tool call. */
export function actionCardModel(action: ActionTool, call: ToolCall) {
  const args = fields(call.detail?.arguments);
  const result = fields(call.detail?.result);
  const raw = toolError(call);
  const presentation = toolPresentation(call);
  const succeeded = toolSucceeded(call);
  const str = (v: unknown) => (typeof v === "string" && v ? v : undefined);
  let what = "";
  if (action === "agent_spawn") {
    const name = str(result.agent) ?? str(args.name) ?? "（未命名）";
    const model = str(result.model) ?? str(args.model);
    what = !succeeded
      ? `想加 ${str(args.name) ?? "一位成员"}${str(args.model) ? `（${str(args.model)}）` : ""}`
      : `${name}${model ? `（${model}）` : ""}`;
  } else if (action === "agent_retire") what = str(args.name) ?? "";
  else if (action === "agent_set_model") what = `${str(args.name) ?? ""} → ${str(args.model) ?? "默认"}`;
  else what = str(args.task_id) ?? str(args.task) ?? str(args.summary)?.slice(0, 80) ?? "";

  const reason = raw;
  const answered = succeeded && !Object.keys(result).length ? plainText(call.detail?.result) : undefined;
  return {
    what,
    presentation,
    reason,
    answered,
    hasDetail: Boolean(reason || call.detail?.error || call.detail?.arguments || call.detail?.result || call.output || needsToolDetail(call)),
  };
}
