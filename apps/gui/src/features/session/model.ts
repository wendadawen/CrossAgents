import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { isModerationError } from "../../lib/moderation.ts";
import { taskState } from "../../lib/taskState.ts";
import { taskWord, type Word } from "../../lib/taskWord.ts";
import { range } from "../../lib/time.ts";
import { fields, plainText, toolError, toolFailed } from "../../lib/toolcall.ts";
import type { ActionTool } from "../../lib/workGroups.ts";
import type { Line, Note, ToolCall } from "./types.ts";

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
 * Turns, model switches and handoffs in the order they happened (a switch before the message
 * it applies to; a handoff after the turn that caused it).
 */
export function byTime(turns: TranscriptTurn[], notes: Note[]): (TranscriptTurn | Note)[] {
  const sorted = notes.slice().sort((a, b) => a.at.localeCompare(b.at));
  const out: (TranscriptTurn | Note)[] = [];
  let i = 0;
  for (const turn of turns) {
    while (i < sorted.length && sorted[i].at <= turn.sent_at) out.push(sorted[i++]);
    out.push(turn);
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

/** Whether a slim-loaded tool call still needs its detail fetched on expansion. */
export function needsToolDetail(step: ToolCall): boolean {
  const flagged = Boolean(step.has_detail || (step as { truncated?: boolean }).truncated);
  return flagged && !step.detail && !step.output;
}

const REFUSAL_PREFIX_RE = /^(conflict|not found|invalid|unsupported)\s*:\s*/i;
const REFUSAL_TEST_RE = /^(conflict|not found|invalid|unsupported)|not recruited/i;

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
