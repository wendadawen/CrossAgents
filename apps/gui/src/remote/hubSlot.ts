import type { HubInfo } from "@bindings/HubInfo";
import type { RemotePhase } from "../bridge";
import type { HostLinkStatus, HostOs, HostSummary } from "../state/hostTypes";
import { isUnauthorizedError, type SlotPhase } from "./slotMachine.ts";
import { cleanHostName } from "./storage.ts";
import { TransportError, type EventHandle, type HubTransport } from "./transportContract.ts";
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
  streamEpoch: number;
  linkUnsub: (() => void) | null;
  closeUnsub: (() => void) | null;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  linkStatus?: LinkStatus;
  connectedRelay?: string;
  backoffIdx: number;
  connectedSince?: number;
  epoch: number;
  lastSeq?: number;
  recovery: Promise<void> | null;
  pausedByBackground: boolean;
  os?: HostOs;
  waitingCount: number;
  runningCount: number;
  statusRefreshTimer: ReturnType<typeof setTimeout> | null;
  statusRefreshInFlight: boolean;
  statusRefreshPending: boolean;
}

const UNAUTHORIZED_MSG = "客户端授权已失效或已被 Hub 吊销";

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
    ...(r.hubId ? { hubId: r.hubId } : {}),
    name: cleanHostName(r.host) || r.host,
    rawHost: r.host,
    ...(slot.os ? { os: slot.os } : {}),
    status: toHostLinkStatus(slot.phase),
    ...(path ? { path } : {}),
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
    detail: "正在连接 Hub…",
    transport: null,
    sseHandle: null,
    streamEpoch: 0,
    linkUnsub: null,
    closeUnsub: null,
    reconnectTimer: null,
    backoffIdx: 0,
    epoch: 0,
    recovery: null,
    pausedByBackground: false,
    waitingCount: 0,
    runningCount: 0,
    statusRefreshTimer: null,
    statusRefreshInFlight: false,
    statusRefreshPending: false,
  };
}

export function clearSlotTimers(slot: HubSlot): void {
  if (slot.reconnectTimer !== null) {
    globalThis.clearTimeout(slot.reconnectTimer);
    slot.reconnectTimer = null;
  }
  if (slot.statusRefreshTimer !== null) {
    globalThis.clearTimeout(slot.statusRefreshTimer);
    slot.statusRefreshTimer = null;
  }
}

export function cancelSlotEvents(slot: HubSlot): void {
  slot.streamEpoch += 1;
  slot.sseHandle?.cancel();
  slot.sseHandle = null;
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
  cancelSlotEvents(slot);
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
  const trimmedHost = info.machine?.hostname?.trim();
  const trimmedHubId = typeof info.hub_id === "string" ? info.hub_id.trim() : "";
  const hostChanged = Boolean(trimmedHost && slot.record.host !== trimmedHost);
  const hubIdChanged = Boolean(trimmedHubId && slot.record.hubId !== trimmedHubId);
  if (hostChanged || hubIdChanged) {
    persist({
      ...(hostChanged ? { host: trimmedHost } : {}),
      ...(hubIdChanged ? { hubId: trimmedHubId } : {}),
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
  onTransportFailure: (err: unknown) => void;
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
    try {
      const infoRes = await t.request("GET", "/v1/info");
      if (!cb.isCurrent()) return;
      if (infoRes.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
      if (infoRes.status >= 200 && infoRes.status < 300) {
        let changed = applySlotInfoBody(slot, infoRes.body, cb.persist);
        const parsed = parseHubInfo(infoRes.body);
        const hasWaiting =
          typeof parsed?.summary?.waiting_count === "number" &&
          Number.isFinite(parsed.summary.waiting_count);
        const hasRunning =
          typeof parsed?.summary?.running_count === "number" &&
          Number.isFinite(parsed.summary.running_count);
        if (!hasWaiting && slot.waitingCount !== 0) {
          slot.waitingCount = 0;
          changed = true;
        }
        if (!hasRunning && slot.runningCount !== 0) {
          slot.runningCount = 0;
          changed = true;
        }
        if (changed) cb.onChange();
      } else {
        cb.onTransportFailure(new TransportError("http", `Hub 状态 HTTP ${infoRes.status}`, infoRes.status));
      }
    } catch (err) {
      if (!cb.isCurrent()) return;
      if (isUnauthorizedError(err)) {
        cb.onUnauthorized(errMsg(err));
        return;
      }
      cb.onTransportFailure(err);
    }
  } finally {
    if (cb.isCurrent()) {
      const refreshAgain = slot.statusRefreshPending && !t.isClosed();
      slot.statusRefreshInFlight = false;
      slot.statusRefreshPending = false;
      if (refreshAgain) void refreshSlotHubStatus(slot, t, cb);
    }
  }
}

export async function refreshSlotPairingMeta(
  slot: HubSlot,
  t: HubTransport,
  cb: SlotSyncCallbacks,
  desiredClientName?: string,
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

  const wantedName = desiredClientName?.trim();
  if (wantedName && slot.record.deviceName !== wantedName && cb.isCurrent()) {
    try {
      const res = await t.request("POST", "/v1/devices/self/name", { name: wantedName });
      if (!cb.isCurrent()) return;
      if (res.status === 401) {
        cb.onUnauthorized(UNAUTHORIZED_MSG);
        return;
      }
      if (res.status >= 200 && res.status < 300) {
        const parsed = JSON.parse(res.body) as { name?: string; level?: string };
        const effectiveName = parsed?.name?.trim() || wantedName;
        const effectiveLevel = parsed?.level || slot.record.level;
        cb.persist({
          deviceName: effectiveName,
          ...(effectiveLevel ? { level: effectiveLevel } : {}),
        });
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
