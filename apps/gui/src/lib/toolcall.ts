// The shared tool-card outcome and observation projection. Display payloads carry no evidence.
import type { Event as HubEvent } from "@bindings/Event";
import type { FileChange } from "@bindings/FileChange";
import type { ToolCallKey } from "@bindings/ToolCallKey";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { TranscriptItem } from "@bindings/TranscriptItem";

export type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;
export type Call = Pick<ToolCall, "key" | "lifecycle" | "detail">;
export type ToolObservation = Extract<HubEvent, { type: "agent.tool_observed" }>["data"];

export function sameToolKey(a: ToolCallKey | null, b: ToolCallKey | null): boolean {
  return !!a && !!b && a.agent_id === b.agent_id && a.session_instance_id === b.session_instance_id &&
    a.message_id === b.message_id && a.vendor_call_id === b.vendor_call_id;
}

export function toolKeyString(key: ToolCallKey): string {
  return JSON.stringify([key.agent_id, key.session_instance_id, key.message_id, key.vendor_call_id]);
}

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

export const toolCallNeedsDetail = (call: ToolCall) => !!call.has_detail && !call.detail && !call.output;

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

/** Canonical value equality for the generated lifecycle, including nested evidence. */
export function toolLifecycleString(lifecycle: ToolLifecycle): string {
  return JSON.stringify(lifecycle, (_key, value: unknown) => {
    if (!value || typeof value !== "object") return value;
    return Object.fromEntries(Object.entries(value).sort(([a], [b]) => a.localeCompare(b)));
  });
}

export function sameToolLifecycle(a: ToolLifecycle, b: ToolLifecycle): boolean {
  return toolLifecycleString(a) === toolLifecycleString(b);
}

// Mirror the core lifecycle transition: confirmed terminal outcomes are immutable,
// while a later confirmed observation can resolve an unknown outcome.
function accepts(current: ToolLifecycle, next: ToolLifecycle): boolean {
  if (sameToolLifecycle(current, next)) return true;
  if (current.state === "terminal") {
    return current.outcome.kind === "unknown" && next.state === "terminal" && next.outcome.kind !== "unknown";
  }
  return next.state === "terminal" || (current.state === "pending" && next.state === "running");
}

/** Applies one persisted observation inside its explicit turn, also used by the live sidebar. */
export function projectToolObservation(items: readonly TranscriptItem[], event: ToolObservation):
  { items: TranscriptItem[]; call: ToolCall } | "gap" | undefined {
  const { key, started, title, kind, lifecycle, output_delta, detail_snapshot } = event;
  if (key.agent_id !== event.id) return;
  const index = items.findIndex(item => item.type === "tool_call" && sameToolKey(item.key, key));
  let call: ToolCall;
  if (index < 0) {
    if (!started || !lifecycle) return;
    call = { type: "tool_call", key, tool_call_id: key.vendor_call_id, title: title ?? "", kind, lifecycle };
  } else {
    const previous = items[index] as ToolCall;
    if (previous.has_detail) return "gap";
    call = { ...previous };
    if (!lifecycle || accepts(previous.lifecycle, lifecycle)) {
      call.lifecycle = lifecycle ?? previous.lifecycle;
      call.title = previous.detail?.command ?? title ?? previous.title;
      call.kind = kind ?? previous.kind;
    }
  }
  if (output_delta !== null) {
    call.output = (call.output ?? "") + output_delta;
    if (call.detail?.output !== undefined) call.detail = { ...call.detail, output: call.detail.output + output_delta };
  }
  if (detail_snapshot) {
    call = {
      ...call,
      title: detail_snapshot.command ?? call.title,
      output: detail_snapshot.output ?? call.output,
      detail: { ...call.detail, ...detail_snapshot, changes: detail_snapshot.changes.length ? detail_snapshot.changes : call.detail?.changes ?? [] },
    };
    if (call.output === undefined) delete call.output;
  }
  const next = items.slice();
  if (index < 0) next.push(call);
  else next[index] = call;
  return { items: next, call };
}
