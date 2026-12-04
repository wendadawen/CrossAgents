import { fields, plainText, toolError, toolPresentation, toolSucceeded } from "../../lib/toolcall.ts";
import { toolCallNeedsDetail } from "../../lib/toolcallObservation.ts";
import type { ActionTool, Step } from "../../lib/workGroups.ts";
import type { ToolCall } from "./types.ts";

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
    hasDetail: Boolean(reason || call.detail?.error || call.detail?.arguments || call.detail?.result || call.output || toolCallNeedsDetail(call)),
  };
}
