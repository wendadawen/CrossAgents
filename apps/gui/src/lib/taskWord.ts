// A task or a round in one word, the way the work group's side and the separators in a
// teammate's conversation say it. Pure, tested through segments.test.ts.

import type { Task } from "@bindings/Task";
import { taskState } from "./taskState.ts";

/** The look a state word and a tick take: v3's state colours, plus 检查's lighter blue. */
export type Tone = "wait" | "act" | "check" | "back" | "ok" | "you" | "off";

/** A state in one word, its tone, and the longer account for its title. */
export type Word = { word: string; tone: Tone; detail: string };

/** v3's `.v3-st` modifier for a tone (检查 reads like 在做; 排队 and 取消 are plain). */
export const stClass = (tone: Tone) => (tone === "act" || tone === "check" ? "act" : tone === "you" || tone === "ok" || tone === "back" ? tone : "");

/** A task in one word: 排队 / 在做 / 检查 / 退回 / 完成, and 失败 / 取消 / 卡住 when it ended or stopped. */
export function taskWord(task: Task, tasks: Task[]): Word {
  const detail = taskState(task, tasks).word;
  const w = (word: string, tone: Tone): Word => ({ word, tone, detail });
  switch (task.status) {
    case "pending":
      return w("排队", "wait");
    case "running":
    case "retrying":
    case "escalated":
    case "waiting_answer":
      return w("在做", "act");
    case "verifying":
    case "reviewing":
      return w("检查", "check");
    case "passed": {
      const failed = task.report?.interrupted || (task.report?.checks ?? []).some((c) => !c.passed);
      return failed ? w("退回", "back") : w("检查", "check");
    }
    case "stalled":
      return w("卡住", "back");
    case "merged":
      return w("完成", "ok");
    case "failed":
      return w("失败", "back");
    case "cancelled":
      return w("取消", "off");
  }
}

