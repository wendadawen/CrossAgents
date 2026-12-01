import type { AgentStatus } from "@bindings/AgentStatus";
import type { TaskStatus } from "@bindings/TaskStatus";

/** How a status reads at a glance: a colour, and whether it is still moving. */
export type Tone = { color: "accent" | "ok" | "warn" | "danger" | "off" | ""; live?: boolean };

const AGENT_TONE: Record<AgentStatus, Tone> = {
  running: { color: "accent", live: true },
  starting: { color: "warn", live: true },
  idle: { color: "ok" },
  stopped: { color: "off" },
  error: { color: "danger" },
};

const TASK_TONE: Record<TaskStatus, Tone> = {
  pending: { color: "off" },
  running: { color: "accent", live: true },
  waiting_answer: { color: "warn" },
  verifying: { color: "accent", live: true },
  retrying: { color: "accent", live: true },
  escalated: { color: "warn" },
  reviewing: { color: "accent", live: true },
  passed: { color: "ok" },
  merged: { color: "ok" },
  failed: { color: "danger" },
  cancelled: { color: "off" },
  stalled: { color: "warn" },
};

export const agentTone = (s: AgentStatus): Tone => AGENT_TONE[s] ?? { color: "" };
export const taskTone = (s: TaskStatus): Tone => TASK_TONE[s] ?? { color: "" };

// Every status of an agent, a run and a task, in the words the sidebar and the task list use.
const LABELS: Record<string, string> = {
  // agents
  starting: "启动中",
  idle: "空闲",
  stopped: "已停止",
  error: "出错",
  // runs
  planning: "规划中",
  awaiting_approval: "待审批",
  running: "进行中",
  paused: "已暂停",
  completed: "已完成",
  // tasks
  pending: "等待",
  waiting_answer: "等回答",
  verifying: "检查中",
  retrying: "重试中",
  escalated: "已上报",
  reviewing: "审查中",
  passed: "待检查",
  merged: "完成",
  failed: "失败",
  cancelled: "已取消",
  stalled: "卡住",
};

export const statusLabel = (s: string): string => LABELS[s] ?? s.replace(/_/g, " ");
