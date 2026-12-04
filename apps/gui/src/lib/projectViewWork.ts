import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import { runState } from "./taskState.ts";

/** The run this session leads now, and the task it last took or reviewed; what its row can add. */
export type SessionWork = { lead: RunDetail | null; task: { task: Task; tasks: Task[] } | null };
export function sessionWork(agentId: string, runs: readonly RunDetail[]): SessionWork {
  const out: SessionWork = { lead: null, task: null };
  for (const detail of runs) {
    if (detail.run.planner === agentId && runState(detail.run.status).bucket !== "ended" && detail.run.created_at > (out.lead?.run.created_at ?? "")) out.lead = detail;
    for (const task of detail.tasks) {
      if ((task.assignee === agentId || task.reviewer === agentId) && task.updated_at > (out.task?.task.updated_at ?? "")) out.task = { task, tasks: detail.tasks };
    }
  }
  return out;
}

export type Executor = { executor: Agent | undefined; template: Agent | undefined; fresh: boolean };
/** The recorded executor and configuration source. Missing records remain unknown. */
export function executorOf(work: Task | Run, agents: Agent[], side: "worker" | "reviewer" = "worker"): Executor {
  const find = (id: string | null) => agents.find((a) => a.id === id);
  if ("planner" in work) {
    // lead_note records a copied lead but does not identify its template.
    return { executor: find(work.planner), template: undefined, fresh: !!work.lead_note };
  }
  const reviewer = side === "reviewer";
  return { executor: find(reviewer ? work.reviewer : work.assignee), template: find(reviewer ? work.reviewer_template : work.worker_template), fresh: reviewer ? work.reviewer_fresh : work.worker_fresh };
}
