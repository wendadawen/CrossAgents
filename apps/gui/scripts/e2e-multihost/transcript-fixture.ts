import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { TimelineEntry } from "@bindings/TimelineEntry";

const longLine = "0123456789".repeat(100);

export const ROUND_STARTED = {
  kind: "round_started",
  id: "round-started",
  seq: 10,
  at: "2026-01-01T00:00:00Z",
  run_id: "r-pro-1",
  work_id: "w-pro-1",
  round: 1,
  title: "多端统一时间线与架构重构专项任务",
} satisfies TimelineEntry;

export const RENDERING_RECEIPT = {
  accepted_seq: 12,
  execution_seq: 13,
  message_id: "rendering-regression",
  input: "检查命令输出和表格",
  from: null,
  accepted_at: "2026-01-01T00:00:00Z",
} satisfies MessageReceipt;

export const renderingTurn = (agentId: string, messageId = RENDERING_RECEIPT.message_id) => ({
  kind: "turn",
  seq: 13,
  message_id: messageId,
  started_at: "2026-01-01T00:00:00Z",
  completed_at: "2026-01-01T00:00:01Z",
  stop_reason: "end_turn",
  items: [
    {
      type: "tool_call",
      tool_call_id: "rendering-command",
      title: "Rendering regression command",
      kind: "shell",
      key: { agent_id: agentId, session_instance_id: `rendering-${agentId}`, message_id: messageId, vendor_call_id: "rendering-command" },
      lifecycle: { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } },
      detail: {
        command: `printf '%s' '${longLine}'`,
        output: Array.from({ length: 60 }, () => longLine).join("\n"),
        exit_code: 0,
        changes: [],
      },
    },
    {
      type: "output",
      stream: "text",
      text: "| Name | Code | Filter | Value | Result |\n| --- | --- | --- | --- | --- |\n| row | `a\\|b` | x\\|y | value | done |",
    },
  ],
} satisfies TimelineEntry);

export const RENDERING_TURN = renderingTurn("a-pro-1");
