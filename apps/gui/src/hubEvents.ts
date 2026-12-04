// Low-level hub SSE event bus, connection status store, and API version gate state.

import { useSyncExternalStore } from "react";
import type { Event as HubEvent } from "@bindings/Event";
import { CONVERSATION_ACTIVITY_TYPES } from "../../../packages/protocol/activity-types.ts";
import { clearRefusals } from "./lib/features.ts";

export type { HubEvent };

/** The hub API this GUI speaks: `API_VERSION` in crates/api-types. */
export const API_VERSION = "v4";

/** "connecting", "connected" or "offline: <reason>". */
export type ConnectionStatus = string;

/** The hub speaks another API version: nothing is asked of it or taken from it. */
export type VersionMismatch = { hub: string; gui: string };

type ConversationActivityEvent = Extract<HubEvent, { type: typeof CONVERSATION_ACTIVITY_TYPES[number] }>;
const activityTypes = new Set<HubEvent["type"]>(CONVERSATION_ACTIVITY_TYPES);
function isConversationActivity(event: HubEvent): event is ConversationActivityEvent {
  return activityTypes.has(event.type);
}
export function conversationActivityAgent(event: HubEvent): string | undefined {
  if (!isConversationActivity(event)) return undefined;
  return "id" in event.data ? event.data.id : mcpEvidenceAgent(event);
}

/** Actual MCP observations have one owner encoded in their typed request key. */
export function mcpEvidenceAgent(event: HubEvent): string | undefined {
  switch (event.type) {
    case "agent.mcp_request":
    case "agent.mcp_caller_disconnected": return event.data.key.agent_id;
    case "agent.mcp_execution": return event.data.key.request.agent_id;
    default: return undefined;
  }
}

const eventListeners = new Set<(event: HubEvent) => void>();
const statusListeners = new Set<() => void>();
let status: ConnectionStatus = "connecting";
let mismatch: VersionMismatch | undefined;
let connectionEpoch = 0;
let latestSeq = 0;

/** Records the highest known event sequence number from snapshots or SSE so early reconnects use `since=`. */
export function noteKnownSeq(seq: number): void {
  if (Number.isFinite(seq) && seq > latestSeq) {
    latestSeq = seq;
  }
}

function setStatus(next: ConnectionStatus) {
  status = next;
  statusListeners.forEach((l) => l());
}

function dispatch(data: string) {
  if (mismatch) return;
  let event: HubEvent;
  try {
    event = JSON.parse(data);
  } catch {
    return;
  }
  if (!event || typeof event !== "object" || typeof event.type !== "string") return;
  if (typeof event.seq === "number") noteKnownSeq(event.seq);
  if (event.type === "device.updated") clearRefusals();
  eventListeners.forEach((l) => l(event));
}

export function onHubEvent(listener: (event: HubEvent) => void): () => void {
  eventListeners.add(listener);
  return () => eventListeners.delete(listener);
}

const subscribeStatus = (l: () => void) => {
  statusListeners.add(l);
  return () => statusListeners.delete(l);
};
const getConnectionStatus = () => status;
const getVersionMismatch = () => mismatch;

export const useConnectionStatus = (): ConnectionStatus => useSyncExternalStore(subscribeStatus, getConnectionStatus);
/** Set while the hub speaks another API version than this GUI. */
export const useVersionMismatch = (): VersionMismatch | undefined => useSyncExternalStore(subscribeStatus, getVersionMismatch);

/** Internal bus coordination hooks shared with hubCacheStore and hub lifecycle modules. */
export const hubEventBus = {
  getStatus: () => status,
  setStatus,
  onStatus: subscribeStatus,
  getMismatch: () => mismatch,
  setMismatch: (next: VersionMismatch | undefined) => {
    mismatch = next;
  },
  getEpoch: () => connectionEpoch,
  bumpEpoch: () => {
    connectionEpoch++;
  },
  getLatestSeq: () => latestSeq,
  setLatestSeq: (seq: number) => {
    latestSeq = seq;
  },
  resetSeq: () => {
    latestSeq = 0;
  },
  dispatch,
};
