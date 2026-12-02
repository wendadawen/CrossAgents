import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { isModerationError } from "../../lib/moderation.ts";
import { taskState } from "../../lib/taskState.ts";
import { range } from "../../lib/time.ts";
import { fields, plainText, toolError, toolFailed } from "../../lib/toolcall.ts";
import { entryAt } from "../../lib/transcriptFold.ts";
import { failed, type ActionTool, type Step } from "../../lib/workGroups.ts";
import type { Note, ToolCall } from "./types.ts";

export const HISTORY_PAGE = 50;

const STOP_TEXT: Record<string, string> = {
  cancelled: "本轮已中断",
  error: "本轮出错结束",
  max_tokens: "达到输出上限",
  max_turn_requests: "达到单轮请求上限",
  refusal: "agent 拒绝了这次请求",
  interrupted: "本轮随上一个 hub 中断，结果未知，未自动重跑",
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
  const last = turns.filter((turn) => !!turn.started_at).at(-1);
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
  const start = turn.started_at ?? turn.sent_at;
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
  let failures = 0;
  let toolDurationMs = 0;

  for (const step of steps) {
    if (failed(step)) failures++;
    if (step.type === "output") {
      thoughts++;
      continue;
    }
    if (step.type === "permission") {
      permissions++;
      continue;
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
  if (parts.length === 0 && permissions > 0 && others === 0) parts.push(`${permissions} 次授权`);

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

  if (failures > 0) parts.push(`${failures} 个失败`);
  return parts.join(" · ");
}

/** Normalizes workspace paths for clean display in the right-hand inspector (`C:\Users\me\repo` → `~/repo`). */
export function formatInspectorPath(rawPath: string): { name: string; parent: string; full: string } {
  const normalized = rawPath.replace(/\\/g, "/").replace(/\/+/g, "/");
  const trimmed = normalized.length > 1 ? normalized.replace(/\/+$/, "") : normalized;
  if (/^[A-Za-z]:$/.test(trimmed)) {
    const drive = `${trimmed}/`;
    return { name: drive, parent: "", full: drive };
  }
  const homeNormalized = trimmed.replace(/^[A-Za-z]:\/Users\/[^/]+|^\/(?:home|Users)\/[^/]+/, "~");
  if (homeNormalized === "~" || homeNormalized === "/") {
    return { name: homeNormalized, parent: "", full: homeNormalized };
  }
  const parts = homeNormalized.split("/");
  const name = parts.pop() || homeNormalized;
  const parent = parts.join("/");
  return { name, parent, full: homeNormalized };
}

/** Aggregates per-file diffs across a session's turns for the inspector's 改动 section (newest touched first). */
export function summarizeSessionChanges(turns: TranscriptTurn[]): {
  files: { path: string; name: string; added: number; removed: number; turnId: string }[];
  totalAdded: number;
  totalRemoved: number;
} {
  const byPath = new Map<string, { path: string; name: string; added: number; removed: number; turnId: string; seq: number }>();
  let totalAdded = 0;
  let totalRemoved = 0;
  let seq = 0;

  for (const turn of turns) {
    if (!turn.diff) continue;
    totalAdded += turn.diff.added;
    totalRemoved += turn.diff.removed;
    for (const f of turn.diff.files) {
      const normalized = f.path.replace(/\\/g, "/");
      const name = normalized.split("/").pop() || normalized;
      const prev = byPath.get(normalized);
      if (prev) {
        prev.added += f.added;
        prev.removed += f.removed;
        prev.turnId = turn.message_id;
        prev.seq = ++seq;
      } else {
        byPath.set(normalized, {
          path: f.path,
          name,
          added: f.added,
          removed: f.removed,
          turnId: turn.message_id,
          seq: ++seq,
        });
      }
    }
  }

  const files = [...byPath.values()]
    .sort((a, b) => b.seq - a.seq)
    .map(({ path, name, added, removed, turnId }) => ({ path, name, added, removed, turnId }));

  return { files, totalAdded, totalRemoved };
}

/** Whether a slim-loaded tool call still needs its detail fetched on expansion. */
export function needsToolDetail(step: ToolCall): boolean {
  const flagged = Boolean(step.has_detail || (step as { truncated?: boolean }).truncated);
  return flagged && !step.detail && !step.output;
}

const REFUSAL_PREFIX_RE = /^(conflict|not found|invalid|unsupported)\s*:\s*/i;
const REFUSAL_TEST_RE = /^(conflict|not found|invalid|unsupported)|not recruited/i;

const RAIL_WIDTH_MIN = 220;
const RAIL_WIDTH_MAX = 520;

/** Clamps rail width to `220..520` px and at most 55% of the pane so conversation keeps room. */
export function clampRailWidth(v: number, paneWidth: number): number {
  const maxByPane = paneWidth > 0 ? Math.max(RAIL_WIDTH_MIN, Math.min(RAIL_WIDTH_MAX, paneWidth * 0.55)) : RAIL_WIDTH_MAX;
  return Math.round(Math.min(maxByPane, Math.max(RAIL_WIDTH_MIN, v)));
}

/** Pure presentation model for an ActionCard tool call. */
export function actionCardModel(action: ActionTool, call: ToolCall) {
  const args = fields(call.detail?.arguments);
  const result = fields(call.detail?.result);
  const raw = toolError(call);
  const refused = toolFailed(call) || REFUSAL_TEST_RE.test(raw ?? "");
  const running = call.status === "pending" || call.status === "in_progress";
  const str = (v: unknown) => (typeof v === "string" && v ? v : undefined);
  let what = "";
  if (action === "agent_spawn") {
    const name = str(result.agent) ?? str(args.name) ?? "（未命名）";
    const model = str(result.model) ?? str(args.model);
    what = refused
      ? `想加 ${str(args.name) ?? "一位成员"}${str(args.model) ? `（${str(args.model)}）` : ""}`
      : `${name}${model ? `（${model}）` : ""}`;
  } else if (action === "agent_retire") what = str(args.name) ?? "";
  else if (action === "agent_set_model") what = `${str(args.name) ?? ""} → ${str(args.model) ?? "默认"}`;
  else what = str(args.task_id) ?? str(args.task) ?? str(args.summary)?.slice(0, 80) ?? "";

  const reason = raw?.replace(REFUSAL_PREFIX_RE, "");
  const answered = Object.keys(result).length ? undefined : plainText(call.detail?.result);
  return {
    what,
    refused,
    running,
    reason,
    answered,
    hasDetail: Boolean((refused && reason) || call.detail?.arguments || needsToolDetail(call)),
  };
}
