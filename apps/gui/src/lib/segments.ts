// A teammate's conversation, cut by task: each task it took is a segment of its own
// conversation, marked where it began with 「#key 标题 · 状态」 (the same separator a Leader's
// conversation draws for each round). The hub records the task's runs; the teammate's first
// run on a task is where its segment starts, and its review starts where the work last ended.
// Pure, tested in segments.test.ts.

import type { Task } from "@bindings/Task";
import type { RunDetail } from "@bindings/RunDetail";
import { taskWord, type Word } from "./taskWord.ts";

export type SegmentMark = {
  /** The task's id: the anchor a link to the segment scrolls to. */
  id: string;
  run_id: string;
  work_id?: string | null;
  planner?: string;
  key: string;
  title: string;
  role: "worker" | "reviewer";
  /** When the segment began. */
  at: string;
  word: Word;
};

type SegmentRun = { run: { id: string; work_id?: string | null; planner?: string }; tasks: readonly Task[]; task_verification?: RunDetail["task_verification"] };

/** The segments of `agent`'s conversation, oldest first, one per task and role. */
export function segmentsOf(agent: string, runs: readonly SegmentRun[]): SegmentMark[] {
  const out = new Map<string, SegmentMark>();
  for (const { run, tasks, task_verification } of runs) {
    for (const task of tasks) {
      const mark = (role: SegmentMark["role"], at: string | null | undefined) => {
        if (!at) return;
        const id = `${task.id}:${role}`;
        if (!out.has(id)) {
          out.set(id, {
            id: task.id,
            run_id: run.id,
            ...(run.work_id !== undefined ? { work_id: run.work_id } : {}),
            ...(run.planner !== undefined ? { planner: run.planner } : {}),
            key: task.key,
            title: task.title,
            role,
            at,
            word: taskWord(task, tasks as Task[], undefined, task_verification?.[task.id]),
          });
        }
      };
      const own = (task.runs ?? []).filter((r) => r.agent === agent);
      if (own.length) mark("worker", own[0].started_at);
      if (task.reviewer === agent || (task.reviewer_template === agent && task.reviewer_session)) {
        const last = task.runs?.[task.runs.length - 1];
        mark("reviewer", last?.ended_at ?? task.updated_at);
      }
    }
  }
  return [...out.values()].sort((a, b) => a.at.localeCompare(b.at));
}

/** The anchor id of a task's segment in a conversation (optionally keyed by start/end edge). */
export const segmentAnchor = (taskId: string, edge?: "start" | "end") =>
  edge ? `segment-${edge}-${taskId}` : `segment-${taskId}`;
