import type { HubInfo } from "@bindings/HubInfo";
import type { RemotePhase, TunnelState } from "../bridge";
import type { HostLinkStatus, HostOs, HostSummary } from "../hostTypes";
import { isUnauthorizedError, parseLegacySlotCounts, type SlotPhase } from "./slotMachine.ts";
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
  phase: SlotPhase;
  detail: string;
  transport: HubTransport | null;
  sseHandle: EventHandle | null;
  sseRetryTimer: ReturnType<typeof setTimeout> | null;
  linkUnsub: (() => void) | null;
  closeUnsub: (() => void) | null;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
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
  statusRefreshTimer: ReturnType<typeof setTimeout> | null;
  statusRefreshInFlight: boolean;
  statusRefreshPending: boolean;
}

const UNAUTHORIZED_MSG = "设备授权已失效或已被主机吊销";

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

function errMsg(err: unknown): string {
  return err instanceof Error && err.message ? err.message : UNAUTHORIZED_MSG;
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
    detail: "正在连接主机…",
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
    globalThis.clearTimeout(slot.reconnectTimer);
    slot.reconnectTimer = null;
  }
  if (slot.sseRetryTimer !== null) {
    globalThis.clearTimeout(slot.sseRetryTimer);
    slot.sseRetryTimer = null;
  }
  if (slot.statusRefreshTimer !== null) {
    globalThis.clearTimeout(slot.statusRefreshTimer);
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

function parseHubInfo(body: string): Partial<HubInfo> | null {
  try {
    const parsed = JSON.parse(body) as Partial<HubInfo> | null;
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch {
    return null;
  }
}

export function applySlotInfoBody(
  slot: HubSlot,
  body: string,
  persist: (patch: Partial<PairingRecord>) => void,
  opts?: { clearAlias?: boolean },
): boolean {
  const info = parseHubInfo(body);
  if (!info) return false;
  let changed = false;
  const nextOs = toHostOs(info.machine?.os);
  if (nextOs && nextOs !== slot.os) {
    slot.os = nextOs;
    changed = true;
  }
  const summary = info.summary;
  if (summary && typeof summary.waiting_count === "number" && Number.isFinite(summary.waiting_count)) {
    if (slot.waitingCount !== summary.waiting_count) {
      slot.waitingCount = summary.waiting_count;
      changed = true;
    }
  }
  if (summary && typeof summary.running_count === "number" && Number.isFinite(summary.running_count)) {
    if (slot.runningCount !== summary.running_count) {
      slot.runningCount = summary.running_count;
      changed = true;
    }
  }
  const trimmed = info.machine?.hostname?.trim();
  const hostChanged = Boolean(trimmed && slot.record.host !== trimmed);
  const clearAlias = Boolean(opts?.clearAlias && slot.record.alias !== undefined);
  if (hostChanged || clearAlias) {
    persist({
      ...(hostChanged ? { host: trimmed } : {}),
      ...(clearAlias ? { alias: "" } : {}),
    });
    changed = false; // persist already notifies listeners
  }
  return changed;
}

export interface SlotSyncCallbacks {
  isCurrent: () => boolean;
  persist: (patch: Partial<PairingRecord>) => void;
  onChange: () => void;
  onUnauthorized: (reason: string) => void;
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
    let changed = false;
    let hasAuthoritativeSummary = false;
    try {
      const infoRes = await t.request("GET", "/v1/info");
      if (!cb.isCurrent()) return;
      if (infoRes.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
      if (infoRes.status >= 200 && infoRes.status < 300) {
        const parsed = parseHubInfo(infoRes.body);
        hasAuthoritativeSummary = Boolean(
          parsed?.summary &&
          typeof parsed.summary.waiting_count === "number" &&
          typeof parsed.summary.running_count === "number",
        );
        if (applySlotInfoBody(slot, infoRes.body, cb.persist)) changed = true;
      }
    } catch (err) {
      if (!cb.isCurrent()) return;
      if (isUnauthorizedError(err)) {
        cb.onUnauthorized(errMsg(err));
        return;
      }
    }

    if (hasAuthoritativeSummary) {
      if (changed) cb.onChange();
      return;
    }

    const [qRes, runsRes, agentsRes] = await Promise.allSettled([
      t.request("GET", "/v1/questions"),
      t.request("GET", "/v1/runs"),
      t.request("GET", "/v1/agents"),
    ]);
    if (!cb.isCurrent()) return;

    for (const r of [qRes, runsRes, agentsRes]) {
      if (r.status === "rejected" && isUnauthorizedError(r.reason)) {
        cb.onUnauthorized(errMsg(r.reason));
        return;
      }
      if (r.status === "fulfilled" && r.value.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
    }

    const okBody = (res: PromiseSettledResult<{ status: number; body: string }>) =>
      res.status === "fulfilled" && res.value.status >= 200 && res.value.status < 300 ? res.value.body : undefined;
    const counts = parseLegacySlotCounts(okBody(qRes), okBody(runsRes), okBody(agentsRes));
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
      if (!cb.isCurrent()) return;
      if (res.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
      if (res.status >= 200 && res.status < 300) {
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
    } catch (err) {
      if (cb.isCurrent() && isUnauthorizedError(err)) {
        cb.onUnauthorized(errMsg(err));
        return;
      }
    }
  }

  if (slot.record.mode === "iroh" && cb.isCurrent()) {
    try {
      const res = await t.request("GET", "/v1/link");
      if (!cb.isCurrent()) return;
      if (res.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
      if (res.status >= 200 && res.status < 300) {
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
    } catch (err) {
      if (cb.isCurrent() && isUnauthorizedError(err)) {
        cb.onUnauthorized(errMsg(err));
      }
    }
  }
}
