// A task or a round in one word, the way the work group's side and the separators in a
// teammate's conversation say it. Pure, tested through segments.test.ts.

import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";
import { taskState } from "./taskState.ts";

/** The look a state word and a tick take: v3's state colours, plus 检查's lighter blue. */
export type Tone = "wait" | "act" | "check" | "back" | "ok" | "you" | "off";

/** A state in one word, its tone, and the longer account for its title. */
export type Word = { word: string; tone: Tone; detail: string };

/** v3's `.v3-st` modifier for a tone (检查 reads like 在做; 排队 and 取消 are plain). */
export const stClass = (tone: Tone) => (tone === "act" || tone === "check" ? "act" : tone === "you" || tone === "ok" || tone === "back" ? tone : "");

/** Hub observations are shared by the round and task surfaces. */
export function activityWord(activity: ExecutionActivity | undefined): Word {
  switch (activity) {
    case "working": return { word: "在做", tone: "act", detail: "有请求正在执行或启动，或正在验收" };
    case "retrying": return { word: "待重试", tone: "wait", detail: "等待自动继续推进" };
    case "waiting_human": return { word: "等你", tone: "you", detail: "等待你的处理" };
    case "stalled": return { word: "卡住", tone: "back", detail: "当前没有请求在执行，也没有自动继续安排" };
    default: return { word: "等待", tone: "wait", detail: "等待 Hub 状态" };
  }
}

/** A task in one word: 排队 / 在做 / 检查 / 退回 / 完成, and 失败 / 取消 / 卡住 when it ended or stopped. */
export function taskWord(task: Task, tasks: Task[], activity?: ExecutionActivity, current?: TaskVerification): Word {
  const reported = task.status === "passed" || task.status === "merged" || task.status === "failed" || task.status === "cancelled";
  if (!reported && activity && activity !== "working") return activityWord(activity);
  if (activity === "working" && ["stalled", "retrying", "escalated"].includes(task.status)) return activityWord(activity);
  const state = taskState(task, tasks, undefined, current);
  const detail = state.word;
  const w = (word: string, tone: Tone): Word => ({ word, tone, detail });
  switch (task.status) {
    case "pending":
      return w("排队", "wait");
    case "running":
      return w("在做", "act");
    case "retrying":
      return w("待重试", "wait");
    case "escalated":
      return w("已升级", "wait");
    case "waiting_answer":
      return w("等回答", "wait");
    case "verifying":
    case "reviewing":
      return w("检查", "check");
    case "passed": {
      return w(detail, state.tone === "danger" ? "back" : "wait");
    }
    case "stalled":
      return w("卡住", "back");
    case "merged":
      return w(detail, state.tone === "ok" ? "ok" : "back");
    case "failed":
      return w("失败", "back");
    case "cancelled":
      return w("取消", "off");
  }
}

