import type { RemotePhase, TunnelState } from "../bridge";
import type { HostLinkStatus, HostOs, HostSummary } from "../hostTypes";
import { cleanHostName } from "./storage.ts";
import type { EventHandle, HubTransport } from "./transport/index.ts";
import type { LinkStatus, PairingRecord } from "./types.ts";

export const STATUS_REFRESH_EVENTS = new Set([
  "human.asked",
  "human.answered",
  "human.dismissed",
  "run.created",
  "run.status_changed",
  "run.landed",
  "run.deleted",
  "agent.created",
  "agent.removed",
  "agent.status_changed",
  "agent.exited",
  "agent.turn_started",
  "agent.turn_completed",
  "hub.started",
]);

export interface HubSlot {
  id: string;
  record: PairingRecord;
  phase: RemotePhase;
  detail: string;
  transport: HubTransport | null;
  sseHandle: EventHandle | null;
  sseRetryTimer: number | null;
  linkUnsub: (() => void) | null;
  closeUnsub: (() => void) | null;
  reconnectTimer: number | null;
  linkStatus?: LinkStatus;
  connectedRelay?: string;
  backoffIdx: number;
  sseRetryAttempt: number;
  epoch: number;
  lastSeq?: number;
  snapshotSeq?: number;
  wakeChecking: boolean;
  pausedByBackground: boolean;
  os?: HostOs;
  waitingCount: number;
  runningCount: number;
  statusRefreshTimer: number | null;
  statusRefreshInFlight: boolean;
  statusRefreshPending: boolean;
}

function toHostOs(raw?: string): HostOs | undefined {
  if (raw === "macos" || raw === "windows" || raw === "linux") return raw;
  return undefined;
}

function toHostLinkStatus(phase: RemotePhase): HostLinkStatus {
  if (phase === "connected") return "connected";
  if (phase === "connecting") return "connecting";
  if (phase === "revoked") return "revoked";
  return "offline";
}

export function toTunnelState(
  phase: RemotePhase,
  detail: string,
  pairing: PairingRecord | null,
  linkStatus?: LinkStatus,
): TunnelState | undefined {
  if (!pairing) return undefined;
  switch (phase) {
    case "connected":
      return {
        status: "connected",
        path:
          linkStatus?.kind === "p2p"
            ? "direct"
            : linkStatus?.kind === "relay"
              ? "relay"
              : undefined,
      };
    case "connecting":
      return { status: "connecting", reason: detail };
    case "revoked":
      return { status: "offline", reason: detail, stopped: true };
    case "offline":
    case "unpaired":
      return { status: "offline", reason: detail, stopped: false };
  }
}

export function slotToHostSummary(slot: HubSlot): HostSummary {
  const r = slot.record;
  const path: HostSummary["path"] =
    slot.phase !== "connected"
      ? undefined
      : slot.linkStatus?.kind === "p2p"
        ? "direct"
        : slot.linkStatus?.kind === "relay"
          ? "relay"
          : r.mode === "direct"
            ? "direct"
            : undefined;
  return {
    id: slot.id,
    kind: "remote",
    name: cleanHostName(r.host, r.alias),
    rawHost: r.host,
    ...(r.alias ? { alias: r.alias } : {}),
    ...(slot.os ? { os: slot.os } : {}),
    status: toHostLinkStatus(slot.phase),
    ...(path ? { path } : {}),
    ...(slot.linkStatus?.p2pInfo?.rttMs !== undefined ? { rttMs: slot.linkStatus.p2pInfo.rttMs } : {}),
    ...(slot.detail ? { reason: slot.detail } : {}),
    ...(slot.phase === "revoked" ? { stopped: true } : {}),
    waitingCount: slot.waitingCount,
    runningCount: slot.runningCount,
    via: r.mode === "iroh" ? "link" : "direct",
    deviceName: r.deviceName,
    deviceId: r.deviceId,
    pairedAt: r.pairedAt,
  };
}

export function createSlot(record: PairingRecord): HubSlot {
  const id = record.id || record.deviceId || record.host;
  return {
    id,
    record: { ...record, id },
    phase: "connecting",
    detail: "正在连接中心…",
    transport: null,
    sseHandle: null,
    sseRetryTimer: null,
    linkUnsub: null,
    closeUnsub: null,
    reconnectTimer: null,
    backoffIdx: 0,
    sseRetryAttempt: 0,
    epoch: 0,
    wakeChecking: false,
    pausedByBackground: false,
    waitingCount: 0,
    runningCount: 0,
    statusRefreshTimer: null,
    statusRefreshInFlight: false,
    statusRefreshPending: false,
  };
}

export function captureSnapshotSeq(slot: HubSlot, body: string): void {
  if (!body.includes('"last_seq"') && !body.includes('"seq"')) return;
  try {
    const parsed = JSON.parse(body) as { last_seq?: unknown; seq?: unknown };
    const candidate =
      typeof parsed.last_seq === "number"
        ? parsed.last_seq
        : typeof parsed.seq === "number"
          ? parsed.seq
          : undefined;
    if (candidate !== undefined && Number.isFinite(candidate) && candidate > (slot.snapshotSeq ?? 0)) {
      slot.snapshotSeq = candidate;
    }
  } catch {
    // ignore non-JSON payload
  }
}

export function clearSlotTimers(slot: HubSlot): void {
  if (slot.reconnectTimer !== null) {
    window.clearTimeout(slot.reconnectTimer);
    slot.reconnectTimer = null;
  }
  if (slot.sseRetryTimer !== null) {
    window.clearTimeout(slot.sseRetryTimer);
    slot.sseRetryTimer = null;
  }
  if (slot.statusRefreshTimer !== null) {
    window.clearTimeout(slot.statusRefreshTimer);
    slot.statusRefreshTimer = null;
  }
}

export async function teardownSlot(slot: HubSlot): Promise<void> {
  clearSlotTimers(slot);
  slot.statusRefreshInFlight = false;
  slot.statusRefreshPending = false;
  slot.linkUnsub?.();
  slot.linkUnsub = null;
  slot.closeUnsub?.();
  slot.closeUnsub = null;
  slot.linkStatus = undefined;
  slot.connectedRelay = undefined;
  slot.sseHandle?.cancel();
  slot.sseHandle = null;
  const prev = slot.transport;
  slot.transport = null;
  if (prev) {
    await prev.close().catch(() => {});
  }
}

function parseSlotCounts(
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

export function applySlotInfoBody(
  slot: HubSlot,
  body: string,
  persist: (patch: Partial<PairingRecord>) => void,
): boolean {
  try {
    const info = JSON.parse(body) as { machine?: { hostname?: string; os?: string } };
    let changed = false;
    const nextOs = toHostOs(info?.machine?.os);
    if (nextOs && nextOs !== slot.os) {
      slot.os = nextOs;
      changed = true;
    }
    const trimmed = info?.machine?.hostname?.trim();
    if (trimmed && slot.record.host !== trimmed) {
      persist({ host: trimmed });
      changed = false; // persist already notifies listeners
    }
    return changed;
  } catch {
    return false;
  }
}

export interface SlotSyncCallbacks {
  isCurrent: () => boolean;
  persist: (patch: Partial<PairingRecord>) => void;
  onChange: () => void;
}

export async function refreshSlotHubStatus(
  slot: HubSlot,
  t: HubTransport,
  cb: SlotSyncCallbacks,
): Promise<void> {
  if (!cb.isCurrent() || t.isClosed()) return;
  if (slot.statusRefreshInFlight) {
    slot.statusRefreshPending = true;
    return;
  }
  slot.statusRefreshInFlight = true;
  try {
    const [infoRes, qRes, runsRes, agentsRes] = await Promise.allSettled([
      t.request("GET", "/v1/info"),
      t.request("GET", "/v1/questions"),
      t.request("GET", "/v1/runs"),
      t.request("GET", "/v1/agents"),
    ]);
    if (!cb.isCurrent()) return;

    let changed = false;
    if (infoRes.status === "fulfilled" && infoRes.value.status >= 200 && infoRes.value.status < 300) {
      if (applySlotInfoBody(slot, infoRes.value.body, cb.persist)) changed = true;
    }

    const okBody = (res: PromiseSettledResult<{ status: number; body: string }>) =>
      res.status === "fulfilled" && res.value.status >= 200 && res.value.status < 300 ? res.value.body : undefined;
    const counts = parseSlotCounts(okBody(qRes), okBody(runsRes), okBody(agentsRes));
    if (counts.waitingCount !== undefined && counts.waitingCount !== slot.waitingCount) {
      slot.waitingCount = counts.waitingCount;
      changed = true;
    }
    if (counts.runningCount !== undefined && counts.runningCount !== slot.runningCount) {
      slot.runningCount = counts.runningCount;
      changed = true;
    }
    if (changed) cb.onChange();
  } finally {
    slot.statusRefreshInFlight = false;
    if (slot.statusRefreshPending && cb.isCurrent() && !t.isClosed()) {
      slot.statusRefreshPending = false;
      void refreshSlotHubStatus(slot, t, cb);
    } else {
      slot.statusRefreshPending = false;
    }
  }
}

export async function refreshSlotPairingMeta(
  slot: HubSlot,
  t: HubTransport,
  cb: SlotSyncCallbacks,
): Promise<void> {
  if (slot.record.deviceId) {
    try {
      const res = await t.request("GET", "/v1/devices");
      if (cb.isCurrent() && res.status >= 200 && res.status < 300) {
        const parsed = JSON.parse(res.body) as {
          devices?: Array<{ id?: string; name?: string; level?: string }>;
        };
        const self = parsed?.devices?.find((d) => d.id === slot.record.deviceId);
        if (self) {
          const effectiveName = self.name?.trim() || slot.record.deviceName;
          const effectiveLevel = self.level || slot.record.level;
          if (effectiveName !== slot.record.deviceName || effectiveLevel !== slot.record.level) {
            cb.persist({
              deviceName: effectiveName,
              ...(effectiveLevel ? { level: effectiveLevel } : {}),
            });
          }
        }
      }
    } catch {
      // keep existing saved device name
    }
  }

  if (slot.record.mode === "iroh") {
    try {
      const res = await t.request("GET", "/v1/link");
      if (cb.isCurrent() && res.status >= 200 && res.status < 300) {
        const parsed = JSON.parse(res.body) as { relay_url?: string | null; addrs?: unknown };
        const nextAddrs = Array.isArray(parsed.addrs)
          ? parsed.addrs.filter((a): a is string => typeof a === "string" && a.trim().length > 0)
          : undefined;
        const nextRelay =
          typeof parsed.relay_url === "string" && parsed.relay_url.trim().length > 0
            ? parsed.relay_url.trim()
            : slot.record.relay;
        const prevAddrs = slot.record.addrs ?? [];
        const addrsChanged =
          nextAddrs !== undefined &&
          (nextAddrs.length !== prevAddrs.length || nextAddrs.some((a, i) => a !== prevAddrs[i]));
        if (addrsChanged || nextRelay !== slot.record.relay) {
          cb.persist({
            relay: nextRelay,
            ...(nextAddrs !== undefined ? { addrs: nextAddrs } : {}),
          });
        }
      }
    } catch {
      // keep existing link meta
    }
  }
}
