import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../state/hostTypes";
import type { LinkStatus, PairingRecord } from "./types.ts";

export type SlotPhase = "connecting" | "connected" | "offline" | "revoked";

export type SlotState = {
  phase: SlotPhase;
  detail: string;
};

export type SlotEvent =
  | { type: "dial_start"; detail: string }
  | { type: "dial_stage"; detail: string }
  | { type: "connected" }
  | { type: "offline"; detail: string }
  | { type: "bg_pause" }
  | { type: "revoked"; detail: string };

/**
 * Pure finite state machine for a remote host slot.
 * Invariant: `"revoked"` is strictly absorbing — no async callback may ever leave it.
 */
export function transitionSlot(state: SlotState, event: SlotEvent): SlotState {
  if (state.phase === "revoked") return state;
  switch (event.type) {
    case "revoked":
      return { phase: "revoked", detail: event.detail || "客户端授权已被 Hub 吊销，请重新配对" };
    case "dial_start":
      return { phase: "connecting", detail: event.detail };
    case "dial_stage":
      return state.phase === "connecting" ? { phase: "connecting", detail: event.detail } : state;
    case "connected":
      return { phase: "connected", detail: "" };
    case "offline":
      return { phase: "offline", detail: event.detail || "连接已断开" };
    case "bg_pause":
      return { phase: "offline", detail: "后台休眠中" };
  }
}

export function formatRevokedNotice(hostDisplayName: string): string {
  const label = hostDisplayName.trim() || "未命名 Hub";
  return `Hub「${label}」的客户端授权已被吊销，已自动移除`;
}

export function appendRevokedNotice(existing: string | undefined, hostDisplayName: string): string {
  const entry = formatRevokedNotice(hostDisplayName);
  if (!existing) return entry;
  if (existing.includes(entry)) return existing;
  return `${existing}；${entry}`;
}

export function isUnauthorizedError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  const e = err as { code?: unknown; status?: unknown };
  return e.code === "unauthorized" || e.status === 401;
}

export function isCancelledError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  return (err as { code?: unknown }).code === "cancelled";
}

export function isBadConfigError(err: unknown): boolean {
  return !!err && typeof err === "object" && (err as { code?: unknown }).code === "bad_config";
}

export function slotStatusString(active: { phase: SlotPhase; detail: string } | null): string {
  if (!active) return "offline: 尚未连接 Hub";
  switch (active.phase) {
    case "connected":
      return "connected";
    case "connecting":
      return "connecting";
    case "revoked":
    case "offline":
      return `offline: ${active.detail || "连接已断开"}`;
  }
}

type ActiveSlotView = {
  id: string;
  phase: SlotPhase;
  detail: string;
  record: PairingRecord;
  linkStatus?: LinkStatus;
  connectedRelay?: string;
};

export function buildRemoteSnapshot(opts: {
  platform: "android" | "web";
  active: ActiveSlotView | null;
  hosts: HostSummary[];
  clientName?: string;
  revokedNotice?: string;
}): RemoteClientSnapshot {
  const { platform, active, hosts, clientName, revokedNotice } = opts;
  return {
    platform,
    phase: active ? active.phase : "unpaired",
    detail: active ? active.detail : "尚未连接 Hub",
    pairing: active ? active.record : null,
    activeHostId: active?.id,
    hosts,
    ...(clientName ? { clientName } : {}),
    linkStatus: active?.linkStatus,
    connectedRelay: active?.connectedRelay,
    ...(revokedNotice ? { revokedNotice } : {}),
  };
}

export function buildRemoteConnectionState(opts: {
  active: ActiveSlotView | null;
  hosts: HostSummary[];
  clientName: string;
  revokedNotice?: string;
}): ConnectionState {
  const { active, hosts, clientName, revokedNotice } = opts;
  return {
    activeHostId: active?.id ?? "",
    hosts,
    clientName,
    ...(revokedNotice ? { revokedNotice } : {}),
  };
}
