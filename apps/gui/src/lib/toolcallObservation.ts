// Identity and reconciliation of persisted tool observations.
import type { Event as HubEvent } from "@bindings/Event";
import type { ToolCallKey } from "@bindings/ToolCallKey";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { ToolCall } from "./toolcall.ts";

export type ToolObservation = Extract<HubEvent, { type: "agent.tool_observed" }>["data"];

export function sameToolKey(a: ToolCallKey | null, b: ToolCallKey | null): boolean {
  return !!a && !!b && a.agent_id === b.agent_id && a.session_instance_id === b.session_instance_id &&
    a.message_id === b.message_id && a.vendor_call_id === b.vendor_call_id;
}

export function toolKeyString(key: ToolCallKey): string {
  return JSON.stringify([key.agent_id, key.session_instance_id, key.message_id, key.vendor_call_id]);
}

export const toolCallNeedsDetail = (call: ToolCall) => !!call.has_detail && !call.detail && !call.output;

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
