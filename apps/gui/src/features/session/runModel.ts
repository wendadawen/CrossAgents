import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { runHash } from "../../lib/routes.ts";
import { doerOf } from "../../lib/doer.ts";
import { activityWord, taskWord, type Word } from "../../lib/taskWord.ts";
import type { Line } from "./types.ts";
import { worksInCheckout } from "../../lib/runMode.ts";
import { isWaitingForUser } from "../../lib/continuation.ts";

/** Whether a round's result still has to be merged by the person. */
export const awaitsLanding = (run: Run): boolean =>
  run.status === "completed" && !run.landed && worksInCheckout(run) && !run.nothing_to_land;

/**
 * A round has durable lifecycle plus Hub-observed execution while it is open.
 */
export function runWord(run: Run, activity?: ExecutionActivity): Word {
  if (isWaitingForUser(run) && (!activity || activity === "waiting_human")) {
    return { word: "等待指令", tone: "you", detail: run.continuation?.next_step ?? "等待你的进一步指令" };
  }
  switch (run.status) {
    case "planning":
    case "running":
      return activityWord(activity);
    case "awaiting_approval":
      return { word: "等你", tone: "you", detail: "计划等你批准" };
    case "paused":
      return { word: "等你", tone: "you", detail: run.note ?? "已暂停，等你决定" };
    case "completed":
      if (awaitsLanding(run)) return { word: "等你", tone: "you", detail: `做完了，等你合并到 ${run.base_branch}` };
      return {
        word: "完成",
        tone: "ok",
        detail: run.landed
          ? `已经在 ${run.base_branch} 上`
          : run.nothing_to_land
            ? "没有改动"
            : !worksInCheckout(run)
              ? "改动已直接写在文件夹里"
              : "完成",
      };
    case "failed":
      return { word: "失败", tone: "back", detail: run.note ?? "失败" };
    case "cancelled":
      return { word: "取消", tone: "off", detail: "已取消" };
  }
}

/**
 * Hide the terminal success or cancellation word in the chat header.
 */
export function headWord(run: Run, activity?: ExecutionActivity): Word | undefined {
  const word = runWord(run, activity);
  return word.tone === "ok" || word.tone === "off" ? undefined : word;
}

/** The round's accepted work, independent of live activity or task colour. */
export function roundProgress(tasks: readonly Pick<Task, "status">[], plannedCount: number) {
  const done = tasks.filter((task) => task.status === "merged").length;
  const total = tasks.length || plannedCount;
  return { done, total, label: total > 0 ? `${done}/${total} 完成` : undefined };
}

/** Builds the rows shown in RunSide: tasks once created, else planned tasks waiting to start. */
export function linesOf(run: Run, tasks: Task[], agents?: Agent[], taskActivity?: Record<string, ExecutionActivity | undefined>, agentId?: string): Line[] {
  if (tasks.length) {
    return [...tasks].sort((a, b) => a.created_at.localeCompare(b.created_at)).map((task) => {
      const word = taskWord(task, tasks, taskActivity?.[task.id]);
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
