// How a task or run reads everywhere: a glyph plus one word, never
// colour alone, and the bucket that decides ordering and the "needs you" count. Pure, so it is
// tested (taskState.test.ts) and shared by the sidebar, cards, boards and strips.

import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { RunStatus } from "@bindings/RunStatus";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";
import type { TaskStatus } from "@bindings/TaskStatus";
import type { CheckResult } from "@bindings/CheckResult";
import { executionOutcome, verificationOutcome, type VerificationTask } from "./executionOutcome.ts";

/** ○ waits on someone · ● moving · ✓ done · ✕ ended without a result. */
export type Glyph = "○" | "●" | "✓" | "✕";
export type StateTone = "accent" | "ok" | "warn" | "danger" | "muted";
/** In display order: what you must act on, what waits, what moves, what is over. */
export type Bucket = "needs_you" | "waiting" | "active" | "ended";

export type State = { glyph: Glyph; word: string; tone: StateTone; bucket: Bucket; live: boolean };

export const BUCKETS: Bucket[] = ["needs_you", "waiting", "active", "ended"];
export const BUCKET_LABEL: Record<Bucket, string> = { needs_you: "需要你", waiting: "等待", active: "进行中", ended: "已结束" };

const s = (glyph: Glyph, word: string, tone: StateTone, bucket: Bucket, live = false): State => ({ glyph, word, tone, bucket, live });

type Sibling = Pick<Task, "key" | "status">;

/** What a state needs of a task: reports are optional in sparse task lists. */
type Reported = Pick<Task, "status" | "attempts" | "depends_on"> & VerificationTask;

function reportedState(task: Reported, current?: TaskVerification): State {
  const evidence = verificationOutcome(task, current);
  return s("○", evidence.word, evidence.tone, "waiting");
}

/** `siblings` (the run's tasks) lets a pending task say which dependencies it still waits for. */
export function taskState(task: Reported, siblings?: Sibling[], activity?: ExecutionActivity, current?: TaskVerification): State {
  const reported = ["passed", "merged", "failed", "cancelled"].includes(task.status);
  if (!reported && activity === "stalled") return s("○", "卡住", "warn", "waiting");
  if (!reported && activity === "retrying") return s("○", "待重试", "warn", "waiting");
  if (!reported && activity === "waiting_human") return s("○", "等你", "warn", "needs_you");
  if (activity === "working" && ["stalled", "retrying", "escalated"].includes(task.status)) return s("●", "运行中", "accent", "active", true);
  const status: TaskStatus = task.status;
  switch (status) {
    case "pending": {
      const open = task.depends_on.filter((key) => !siblings || siblings.find((t) => t.key === key)?.status !== "merged");
      return s("○", open.length ? `等 ${open.join("、")}` : "排队中", "muted", "waiting");
    }
    case "running":
      return s("●", task.attempts > 1 ? `第 ${task.attempts} 次尝试` : "运行中", "accent", "active", true);
    case "waiting_answer":
      return s("○", "等回答", "warn", "waiting");
    case "verifying":
      return s("●", "验收中", "accent", "active", true);
    case "retrying":
      return s("○", "待重试", "warn", "waiting");
    case "escalated":
      return s("○", "已升级", "warn", "waiting");
    case "reviewing":
      return s("●", "审查中", "accent", "active", true);
    case "passed":
      return reportedState(task, current);
    case "stalled":
      return s("○", "卡住", "warn", "waiting");
    case "merged": {
      const evidence = verificationOutcome(task, current);
      if (task.report && (task.report.forced || task.report.checks.length || task.report.unchecked || task.report.interrupted || task.report.receipt || task.report.verified_sha || task.report.summary || task.report.failure) && evidence.kind !== "passed") {
        return s("✓", `完成 · ${evidence.word}`, evidence.tone, "ended");
      }
      return s("✓", "完成", "ok", "ended");
    }
    case "failed":
      return s("✕", "失败", "danger", "ended");
    case "cancelled":
      return s("✕", "已取消", "muted", "ended");
  }
}

export function runState(status: RunStatus): State {
  switch (status) {
    case "planning":
      return s("●", "拆解中", "accent", "active", true);
    case "awaiting_approval":
      return s("○", "待审批", "warn", "needs_you");
    case "running":
      return s("●", "进行中", "accent", "active", true);
    case "paused":
      return s("○", "已暂停", "warn", "needs_you");
    case "completed":
      return s("✓", "已完成", "ok", "ended");
    case "failed":
      return s("✕", "失败", "danger", "ended");
    case "cancelled":
      return s("✕", "已取消", "muted", "ended");
  }
}

/** Tasks grouped by bucket in display order, empty groups left out; plan order inside. */
export function groupTasks<T extends Reported>(tasks: T[]): { bucket: Bucket; tasks: T[] }[] {
  return BUCKETS.map((bucket) => ({ bucket, tasks: tasks.filter((t) => taskState(t).bucket === bucket) })).filter((g) => g.tasks.length);
}

/** "3/5 完成 · 2 进行中", the run's progress in one phrase. */
export function progress(tasks: (Reported & { id?: string })[], activity?: Record<string, ExecutionActivity | undefined>): string {
  if (!tasks.length) return "";
  const merged = tasks.filter((t) => t.status === "merged").length;
  const active = tasks.filter((t) => taskState(t, undefined, t.id ? activity?.[t.id] : undefined).bucket === "active").length;
  const failed = tasks.filter((t) => t.status === "failed").length;
  return [`${merged}/${tasks.length} 完成`, active && `${active} 进行中`, failed && `${failed} 失败`].filter(Boolean).join(" · ");
}

/** Whether a run has not finished yet. */
export const isRunActive = (status: RunStatus): boolean =>
  status === "planning" || status === "awaiting_approval" || status === "running" || status === "paused";

/**
 * "3/4 检查通过", from a task's latest acceptance. Empty when no check has run: the task has not
 * been verified, and counting its spec's commands as failures would say something untrue.
 */
export function checksPassed(checks: CheckResult[]): string {
  if (!checks.length) return "";
  return `${checks.filter((c) => executionOutcome(c).kind === "passed").length}/${checks.length} 检查通过`;
}
