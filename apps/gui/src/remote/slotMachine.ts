import type { ConnectionState, RemoteClientSnapshot, TunnelState } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { cleanHostName } from "./storage.ts";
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
      return { phase: "revoked", detail: event.detail || "设备授权已被主机吊销，请重新配对" };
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
  const label = hostDisplayName.trim() || "未命名主机";
  return `主机「${label}」的设备授权已被吊销，已自动移除`;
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

export function slotStatusString(active: { phase: SlotPhase; detail: string } | null): string {
  if (!active) return "offline: 尚未配对主机";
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
  revokedNotice?: string;
}): RemoteClientSnapshot {
  const { platform, active, hosts, revokedNotice } = opts;
  return {
    platform,
    phase: active ? active.phase : "unpaired",
    detail: active ? active.detail : "尚未配对主机",
    pairing: active ? active.record : null,
    activeHostId: active?.id,
    hosts,
    linkStatus: active?.linkStatus,
    connectedRelay: active?.connectedRelay,
    ...(revokedNotice ? { revokedNotice } : {}),
  };
}

export function buildRemoteConnectionState(opts: {
  active: ActiveSlotView | null;
  hosts: HostSummary[];
  defaultDeviceName: string;
  tunnel: TunnelState | undefined;
  revokedNotice?: string;
}): ConnectionState {
  const { active, hosts, defaultDeviceName, tunnel, revokedNotice } = opts;
  const r = active?.record ?? null;
  return {
    mode: "remote",
    bundledHub: false,
    activeHostId: active?.id,
    hosts,
    defaultDeviceName,
    ...(revokedNotice ? { revokedNotice } : {}),
    remote: r
      ? {
          target: { host: cleanHostName(r.host, r.alias) || r.host },
          via: r.mode === "iroh" ? "link" : "direct",
          deviceName: r.deviceName,
          deviceId: r.deviceId,
          pairedAt: r.pairedAt,
        }
      : undefined,
    tunnel,
  };
}

/** Legacy fallback counter when an older Hub omits authoritative `HubInfo.summary`. */
export function parseLegacySlotCounts(
  questionsBody?: string,
  runsBody?: string,
  agentsBody?: string,
): { waitingCount?: number; runningCount?: number } {
  const approvalRunIds = new Set<string>();
  let openItems = 0;
  let questionsOk = false;
  if (questionsBody !== undefined) {
    try {
      const parsed = JSON.parse(questionsBody) as {
        items?: Array<{ status?: string; kind?: string; action?: string; run_id?: string | null; task_id?: string | null }>;
      };
      if (Array.isArray(parsed.items)) {
        questionsOk = true;
        for (const item of parsed.items) {
          if (item?.status !== "open" || item.kind === "notice") continue;
          openItems += 1;
          if (item.action === "approval" && item.run_id && !item.task_id) {
            approvalRunIds.add(item.run_id);
          }
        }
      }
    } catch {
      // ignore malformed payload
    }
  }

  let waitingRuns = 0;
  let runningRuns = 0;
  let runsOk = false;
  if (runsBody !== undefined) {
    try {
      const parsed = JSON.parse(runsBody) as {
        runs?: Array<{
          id?: string;
          status?: string;
          landed?: unknown;
          in_place?: boolean;
          nothing_to_land?: boolean;
          config?: { auto_approve?: boolean; policy?: { plan_approval?: string } | null };
        }>;
      };
      if (Array.isArray(parsed.runs)) {
        runsOk = true;
        for (const run of parsed.runs) {
          if (!run) continue;
          if (run.status === "running" || run.status === "planning") {
            runningRuns += 1;
          } else if (
            run.status === "awaiting_approval" &&
            (run.config?.policy?.plan_approval ?? "required") === "required" &&
            !run.config?.auto_approve &&
            (!run.id || !approvalRunIds.has(run.id))
          ) {
            waitingRuns += 1;
          } else if (run.status === "completed" && !run.landed && !run.in_place && !run.nothing_to_land) {
            waitingRuns += 1;
          }
        }
      }
    } catch {
      // ignore malformed payload
    }
  }

  let runningAgents = 0;
  let agentsOk = false;
  if (agentsBody !== undefined) {
    try {
      const parsed = JSON.parse(agentsBody) as {
        agents?: Array<{ status?: string; archived_at?: string | null }>;
      };
      if (Array.isArray(parsed.agents)) {
        agentsOk = true;
        for (const a of parsed.agents) {
          if (a && !a.archived_at && (a.status === "running" || a.status === "starting")) {
            runningAgents += 1;
          }
        }
      }
    } catch {
      // ignore malformed payload
    }
  }

  return {
    ...(questionsOk || runsOk
      ? { waitingCount: (questionsOk ? openItems : 0) + (runsOk ? waitingRuns : 0) }
      : {}),
    ...(agentsOk || runsOk ? { runningCount: Math.max(runningAgents, runningRuns) } : {}),
  };
}
