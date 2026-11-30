/** 在做 / 等你 / 完成 / 失败 / 灰。 */
export type Status = "doing" | "wait" | "ok" | "bad" | "idle";

export const STATUS_WORD: Record<Status, string> = {
  doing: "在做",
  wait: "等你",
  ok: "完成",
  bad: "失败",
  idle: "空闲",
};
