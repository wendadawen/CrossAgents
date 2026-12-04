import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import { runHash } from "../../lib/routes.ts";
import { doerOf } from "../../lib/doer.ts";
import { taskWord } from "../../lib/taskWord.ts";
import type { Line } from "./types.ts";

/** The round's accepted work, independent of live activity or task colour. */
export function roundProgress(tasks: readonly Pick<Task, "status">[], plannedCount: number) {
  const done = tasks.filter((task) => task.status === "merged").length;
  const total = tasks.length || plannedCount;
  return { done, total, label: total > 0 ? `${done}/${total} 完成` : undefined };
}

/** Builds the rows shown in RunSide: tasks once created, else planned tasks waiting to start. */
export function linesOf(run: Run, tasks: Task[], agents?: Agent[], taskActivity?: Record<string, ExecutionActivity | undefined>, agentId?: string, taskVerification?: RunDetail["task_verification"]): Line[] {
  if (tasks.length) {
    return [...tasks].sort((a, b) => a.created_at.localeCompare(b.created_at)).map((task) => {
      const word = taskWord(task, tasks, taskActivity?.[task.id], taskVerification?.[task.id]);
      const going = !["merged", "failed", "cancelled"].includes(task.status);
      const assignee = doerOf(task, agents);
      const who = assignee?.agent ?? agents?.find((agent) => agent.id === (task.assignee ?? task.worker_template));
      const tip = [task.title, word.detail, assignee?.note, task.depends_on.length > 0 && `依赖 ${task.depends_on.join(", ")}`, going && task.progress].filter(Boolean).join("\n");
      const href = agentId
        ? `#/s/${encodeURIComponent(agentId)}/round/${encodeURIComponent(run.id)}/${encodeURIComponent(task.id)}`
        : runHash(run, task.id);
      return { key: task.id, title: task.title, word, who, href, tip };
    });
  }
  const waiting = run.status === "awaiting_approval";
  const fallback = agents?.find((a) => a.id === run.config.worker);
  return run.plan.map((p): Line => ({
    key: p.key,
    title: p.title,
    word: waiting
      ? { word: "等你", tone: "you", detail: "计划等你批准" }
      : { word: "排队", tone: "wait", detail: "还没开始" },
    who: (p.assignee ? agents?.find((a) => a.id === p.assignee) : undefined) ?? fallback,
    tip: [p.title, p.spec.goal, p.depends_on?.length && `依赖 ${p.depends_on.join(", ")}`].filter(Boolean).join("\n"),
  }));
}

/** Localized terminal summary shown in the round header/progress area (never inside `等你`). */
export function terminalRunNote(run: Run): string | undefined {
  if (run.status === "cancelled") {
    return run.note && run.note.trim().toLowerCase() !== "cancelled" ? run.note : "本轮已取消";
  }
  if (run.status === "failed") {
    return run.note ?? "本轮执行失败";
  }
  return undefined;
}
