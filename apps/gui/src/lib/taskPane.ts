// The task pane's rows: the round's real tasks (what task_create added, task_update renamed,
// and each task's own state), else the plan while it still waits for approval. Pure, tested
// in taskPane.test.ts.

import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { taskWord, type Word } from "./taskWord.ts";

export type PaneRow = {
  key: string;
  /** The task's id; absent for a plan row, which is not a task yet. */
  id?: string;
  title: string;
  word: Word;
  /** Who does it: the agent id for a task, the plan's assignee name for a plan row. */
  doer: string | null;
  after: string[];
};

/** Tasks in creation order (the hub lists them so already; ties keep their order). */
export function paneRows(run: Run, tasks: Task[]): PaneRow[] {
  if (tasks.length) {
    return tasks
      .map((t, i) => ({ t, i }))
      .sort((a, b) => a.t.created_at.localeCompare(b.t.created_at) || a.i - b.i)
      .map(({ t }) => ({ key: t.key, id: t.id, title: t.title, word: taskWord(t, tasks), doer: t.worker_template ?? t.assignee, after: t.depends_on }));
  }
  const waiting = run.status === "awaiting_approval";
  const word: Word = waiting ? { word: "等你", tone: "you", detail: "计划等你批准" } : { word: "排队", tone: "wait", detail: "还没开始" };
  return run.plan.map((p) => ({ key: p.key, title: p.title, word, doer: p.assignee, after: p.depends_on }));
}
