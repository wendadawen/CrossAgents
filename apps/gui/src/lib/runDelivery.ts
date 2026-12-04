import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Run } from "@bindings/Run";
import { activityWord, type Word } from "./taskWord.ts";
import { isWaitingForUser } from "./continuation.ts";

/** Whether a round has an actual pending delivery and can be landed by the person. */
export const awaitsLanding = (run: Run): boolean =>
  (run.status === "completed" || run.status === "failed") && run.delivery?.state === "pending";

export const deliveryTarget = (run: Run): string => run.delivery?.target ?? run.base_branch;

export function deliveryWord(run: Run): string {
  switch (run.delivery?.state) {
    case "no_changes": return "没有改动";
    case "pending": return `改动待合并到 ${deliveryTarget(run)}`;
    case "merged": return `已合并到 ${deliveryTarget(run)}`;
    case "squashed": return `已压缩合并到 ${deliveryTarget(run)}`;
    case "pr_opened": return "已创建 PR";
    case "in_place": return "改动在工作目录里";
    default: return "交付状态未知";
  }
}

export function verificationWord(run: Run): string {
  switch (run.delivery?.verification) {
    case "verified": return "当前版本已验证";
    case "stale": return "旧版本有检查记录，当前版本未验证";
    case "failed": return "当前版本检查失败";
    default: return "当前版本未验证";
  }
}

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
      if (awaitsLanding(run)) return { word: "等你", tone: "you", detail: `做完了，等你合并到 ${deliveryTarget(run)}` };
      return { word: "完成", tone: "ok", detail: deliveryWord(run) };
    case "failed":
      return { word: "失败", tone: "back", detail: [run.note, deliveryWord(run)].filter(Boolean).join(" · ") };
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
