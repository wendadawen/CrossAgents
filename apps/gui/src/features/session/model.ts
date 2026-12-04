import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { isModerationError } from "../../lib/moderation.ts";
import { taskState } from "../../lib/taskState.ts";
import { range } from "../../lib/time.ts";
import { entryAt } from "../../lib/transcriptFold.ts";
import type { Note } from "./types.ts";

export const HISTORY_PAGE = 50;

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
