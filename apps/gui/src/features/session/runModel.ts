import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { taskWord, type Word } from "../../lib/taskWord.ts";
import type { Line } from "./types.ts";

/** Whether a round's result still has to be merged by the person. */
export const awaitsLanding = (run: Run): boolean =>
  run.status === "completed" && !run.landed && !run.in_place && !run.nothing_to_land;

/**
 * A round in one word, for the round picker: 在做 while the Leader plans, works or wraps up;
 * 等你 while the plan, a pause or the merge waits on the person; 完成, 失败, 取消 once it ended.
 */
export function runWord(run: Run, tasks: Task[] = []): Word {
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  switch (run.status) {
    case "planning":
      return { word: "在做", tone: "act", detail: "Leader 在拆计划" };
    case "awaiting_approval":
      return { word: "等你", tone: "you", detail: "计划等你批准" };
    case "running":
      return allEnded
        ? { word: "在做", tone: "act", detail: "任务都结束了，Leader 在收尾" }
        : { word: "在做", tone: "act", detail: "任务在做" };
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
            : run.in_place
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
 * The round's word for the header: only 在做, 等你 and 失败. A round
 * that ended well, or was cancelled, says nothing there: it is not a state anyone acts on.
 */
export function headWord(run: Run, tasks: Task[] = []): Word | undefined {
  const word = runWord(run, tasks);
  return word.tone === "act" || word.tone === "you" || word.word === "失败" ? word : undefined;
}

function doerOf(task: Task, agents?: Agent[]): Agent | undefined {
  const find = (id: string | null) => (id ? agents?.find((a) => a.id === id) : undefined);
  return find(task.worker_template) ?? find(task.assignee);
}

function matchesAgentRef(agent: Agent, ref: string): boolean {
  return agent.id === ref || agent.name.toLowerCase() === ref.toLowerCase();
}

/** Builds the rows shown in RunSide: tasks once created, else planned tasks waiting to start. */
export function linesOf(run: Run, tasks: Task[], agents?: Agent[]): Line[] {
  if (tasks.length) {
    return tasks.map((task) => {
      const word = taskWord(task, tasks);
      const going = !["merged", "failed", "cancelled"].includes(task.status);
      const tip = [task.title, going && task.progress ? task.progress : word.detail].filter(Boolean).join("\n");
      const who = doerOf(task, agents);
      const href =
        who && task.runs?.some((r) => r.agent === who.id)
          ? `#/s/${encodeURIComponent(who.id)}/segment/${encodeURIComponent(task.id)}`
          : `#/runs/${run.id}/tasks/${task.id}`;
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
    who: (p.assignee ? agents?.find((a) => matchesAgentRef(a, p.assignee!)) : undefined) ?? fallback,
    tip: [p.title, p.spec.goal].filter(Boolean).join("\n"),
  }));
}

/** Summarizes workspace and diff availability for a team run side panel. */
export function summarizeRunDiff(run: Run, tasks: Task[]) {
  const mergedCount = tasks.filter((t) => t.status === "merged").length;
  const changedTaskCount = tasks.filter(
    (t) => Boolean(t.report?.diff_stat) || t.status === "merged" || t.status === "reviewing" || t.status === "verifying",
  ).length;
  const hasRepo = Boolean(run.repo);
  const hasDiff = !run.in_place && !run.nothing_to_land && (changedTaskCount > 0 || run.status === "completed" || run.status === "running");
  return { hasRepo, hasDiff, changedTaskCount, mergedCount };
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
