// The shared tool-card outcome and display payloads. Display payloads carry no evidence.
import type { FileChange } from "@bindings/FileChange";
import type { TranscriptItem } from "@bindings/TranscriptItem";

export type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;
export type Call = Pick<ToolCall, "key" | "lifecycle" | "detail">;

export function toolState(call: Call) {
  if (!call.key) return "unknown";
  return call.lifecycle.state === "terminal" ? call.lifecycle.outcome.kind : call.lifecycle.state;
}

export const toolRunning = (call: Call) => {
  const state = toolState(call);
  return state === "pending" || state === "running";
};
export const toolSucceeded = (call: Call) => toolState(call) === "succeeded";
export const toolFailed = (call: Call) => toolState(call) === "failed";
export const toolShowsStat = toolSucceeded;

export function toolPresentation(call: Call) {
  const state = toolState(call);
  switch (state) {
    case "pending": return { state, label: "等待中", tone: "running" } as const;
    case "running": return { state, label: "进行中", tone: "running" } as const;
    case "succeeded": return { state, label: "成功", tone: "ok" } as const;
    case "failed": {
      const outcome = call.lifecycle.state === "terminal" ? call.lifecycle.outcome : undefined;
      const exitCode = outcome?.kind === "failed" && outcome.evidence.source === "vendor_exit" ? outcome.evidence.code : undefined;
      return { state, label: "失败", tone: "danger", exitCode } as const;
    }
    case "refused": return { state, label: "已拒绝", tone: "danger" } as const;
    case "cancelled": return { state, label: "已取消", tone: "warn" } as const;
    case "unknown": return { state, label: "结果未知", tone: "warn" } as const;
  }
}

/** A tool result as words: the text inside an MCP `content` wrapper (Codex reports it as is), or the result itself. */
export function plainText(text?: string): string | undefined {
  try {
    const content = JSON.parse(text ?? "")?.content;
    if (Array.isArray(content)) return content.map((c: { text?: unknown }) => (typeof c?.text === "string" ? c.text : "")).join("\n");
  } catch {
    // Not JSON: already plain.
  }
  return text;
}

/** The fields of a tool's JSON arguments or result, or nothing when it is not JSON. */
export function fields(text?: string): Record<string, unknown> {
  if (!text) return {};
  try {
    const value = JSON.parse(text);
    // MCP results wrap the payload as content[0].text.
    const inner = value?.content?.[0]?.text;
    if (typeof inner === "string") return fields(inner) ?? {};
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

/** Display the supplied reason only for a confirmed unsuccessful outcome. */
export function toolError(call: Call): string | undefined {
  const state = toolState(call);
  if (state !== "failed" && state !== "refused" && state !== "cancelled") return undefined;
  if (call.detail?.error) return call.detail.error;
  const result = fields(call.detail?.result);
  return Object.keys(result).length ? undefined : plainText(call.detail?.result);
}

export function toolChanges(call: Call): FileChange[] {
  return toolSucceeded(call) ? call.detail?.changes ?? [] : [];
}
