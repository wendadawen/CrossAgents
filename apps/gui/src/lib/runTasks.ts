import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";

/** Who does a task: the live worker, else the teammate it went to, else the run's default. */
export function taskOwner(task: Task, run: Run, agents: Agent[]): Agent | undefined {
  const find = (id: string | null) => (id ? agents.find((a) => a.id === id) : undefined);
  return find(task.assignee) ?? find(task.worker_template) ?? find(run.config.worker);
}

/** Finds a task (and its run) among the loaded runs. */
export function findTask(tree: RunDetail[] | undefined, taskId: string | undefined): { run: Run; task: Task; tasks: Task[]; verification?: TaskVerification } | undefined {
  if (!tree || !taskId) return undefined;
  for (const d of tree) {
    const task = d.tasks.find((t) => t.id === taskId);
    if (task) return { run: d.run, task, tasks: d.tasks, verification: d.task_verification?.[task.id] };
  }
  return undefined;
}
