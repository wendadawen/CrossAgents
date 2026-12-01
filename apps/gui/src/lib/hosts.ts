import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostLinkStatus, HostOs, HostSummary } from "../hostTypes";

export type MultiHostInput = {
  connection?: ConnectionState;
  remote?: RemoteClientSnapshot;
  activeHubName?: string;
  activeHubOs?: string;
  localHubName?: string;
  localOs?: string;
  localWaiting?: number;
  localRunning?: number;
};

export type MultiHostView = {
  hosts: HostSummary[];
  activeHost: HostSummary | undefined;
  activeHostId: string;
  otherWaitingHosts: HostSummary[];
  totalOtherWaiting: number;
  isMultiHost: boolean;
};

const MAC_PATTERNS: ReadonlyArray<[RegExp, string]> = [
  [/\bimac\b/i, "iMac"],
  [/\bmacbook[\s_-]*pro\b/i, "Pro"],
  [/\bmac[\s_-]*pro\b/i, "Pro"],
  [/\bmacbook[\s_-]*air\b/i, "Air"],
  [/\bmac[\s_-]*mini\b/i, "Mini"],
  [/\bmac[\s_-]*studio\b/i, "Stu"],
];

const CJK_RE = /[\u3400-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/;

function normalizeOs(raw: string | undefined): HostOs | undefined {
  if (!raw) return undefined;
  const s = raw.toLowerCase();
  if (s === "macos" || s === "darwin" || s === "mac") return "macos";
  if (s === "windows" || s === "win32" || s === "win") return "windows";
  if (s === "linux") return "linux";
  return undefined;
}

function remotePhaseToLinkStatus(phase: RemoteClientSnapshot["phase"]): HostLinkStatus {
  switch (phase) {
    case "connected":
      return "connected";
    case "connecting":
      return "connecting";
    case "revoked":
      return "revoked";
    case "offline":
    case "unpaired":
      return "offline";
  }
}

/** Returns trimmed custom alias when present, otherwise trims raw hostname and strips `.local`/`.lan`. */
export function cleanHostName(raw: string, alias?: string): string {
  const custom = alias?.trim();
  if (custom) return custom;
  const trimmed = raw.trim();
  if (!trimmed) return "";
  const stripped = trimmed.replace(/\.(?:local|lan)$/i, "");
  return stripped || trimmed;
}

/** Derives a compact 2-4 character tile badge for the 54px desktop host rail. */
export function hostShortBadge(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return "?";
  for (const [pattern, badge] of MAC_PATTERNS) {
    if (pattern.test(trimmed)) return badge;
  }
  if (CJK_RE.test(trimmed)) {
    const compact = trimmed.replace(/\s+/g, "");
    return Array.from(compact).slice(0, 2).join("");
  }
  const tokens = trimmed.split(/[\s._-]+/).filter(Boolean);
  const acronym = tokens.find((token) => /^(?=.*[A-Z])[A-Z0-9]{2,4}$/.test(token));
  if (acronym) return acronym;
  const head = tokens[0] ?? trimmed;
  if (head.length <= 3) {
    return head.length === 1
      ? head.toUpperCase()
      : head === head.toUpperCase()
        ? head
        : head.charAt(0).toUpperCase() + head.slice(1).toLowerCase();
  }
  return head.charAt(0).toUpperCase() + head.slice(1, 3).toLowerCase();
}

/** Resolves the active host identifier from connection state or mobile remote snapshot. */
export function hostIdOfConnection(
  connection?: ConnectionState,
  remote?: RemoteClientSnapshot,
): string {
  if (remote) {
    if (remote.activeHostId) return remote.activeHostId;
    if (remote.pairing) return remote.pairing.id ?? remote.pairing.deviceId;
    return remote.phase === "unpaired" ? "" : "remote";
  }
  if (connection) {
    if (connection.activeHostId) return connection.activeHostId;
    return connection.mode === "remote" ? (connection.remote?.deviceId ?? "remote") : "local";
  }
  return "local";
}

function normalizeHostEntry(host: HostSummary, input: MultiHostInput, activeHostId: string): HostSummary {
  const isLocal = host.kind === "local" || host.id === "local";
  const isActive = host.id === activeHostId;
  const liveActiveName = isActive ? input.activeHubName?.trim() : undefined;
  const rawHost = liveActiveName
    ? liveActiveName
    : isLocal && input.localHubName?.trim()
      ? input.localHubName.trim()
      : (host.rawHost || host.name);
  const liveActiveOs = isActive ? normalizeOs(input.activeHubOs) : undefined;
  return {
    ...host,
    rawHost,
    name: cleanHostName(rawHost, host.alias) || "本机",
    os: liveActiveOs ?? host.os ?? (isLocal ? normalizeOs(input.localOs) : undefined),
    waitingCount: isLocal && input.localWaiting !== undefined ? input.localWaiting : host.waitingCount,
    runningCount: isLocal && input.localRunning !== undefined ? input.localRunning : host.runningCount,
  };
}

function fallbackLocalHost(input: MultiHostInput, isActive: boolean): HostSummary {
  const { connection, activeHubName, activeHubOs, localHubName, localOs, localWaiting, localRunning } = input;
  const rawHost =
    (isActive ? activeHubName?.trim() : undefined) ||
    localHubName?.trim() ||
    connection?.defaultDeviceName?.trim() ||
    "本机";
  const status: HostLinkStatus =
    connection?.mode === "local" && connection.bundledHub === false ? "offline" : "connected";
  return {
    id: "local",
    kind: "local",
    name: cleanHostName(rawHost) || "本机",
    rawHost,
    os: normalizeOs(isActive ? (activeHubOs ?? localOs) : localOs),
    status,
    path: "local",
    waitingCount: localWaiting ?? 0,
    runningCount: localRunning ?? 0,
  };
}

function fallbackRemoteHostFromConnection(connection: ConnectionState, input: MultiHostInput, activeHostId: string): HostSummary | undefined {
  if (connection.mode !== "remote" || !connection.remote) return undefined;
  const { remote, tunnel } = connection;
  const isActive = remote.deviceId === activeHostId;
  const rawHost = (isActive && input.activeHubName?.trim()) || remote.target.host;
  const status: HostLinkStatus = !tunnel
    ? "offline"
    : tunnel.status === "connected"
      ? "connected"
      : tunnel.status === "connecting"
        ? "connecting"
        : tunnel.stopped
          ? "revoked"
          : "offline";
  return {
    id: remote.deviceId,
    kind: "remote",
    name: cleanHostName(rawHost) || rawHost,
    rawHost,
    os: isActive ? normalizeOs(input.activeHubOs) : undefined,
    status,
    path: tunnel?.path,
    reason: tunnel?.reason,
    stopped: tunnel?.stopped,
    waitingCount: 0,
    runningCount: 0,
    via: remote.via,
    deviceName: remote.deviceName,
    deviceId: remote.deviceId,
    pairedAt: remote.pairedAt,
  };
}

function fallbackRemoteHostFromSnapshot(remote: RemoteClientSnapshot, input: MultiHostInput, activeHostId: string): HostSummary | undefined {
  const { pairing, phase, detail, linkStatus } = remote;
  if (!pairing) return undefined;
  const id = pairing.id ?? pairing.deviceId;
  const isActive = id === activeHostId;
  const rawHost = (isActive && input.activeHubName?.trim()) || pairing.host;
  return {
    id,
    kind: "remote",
    name: cleanHostName(rawHost, pairing.alias) || rawHost,
    rawHost,
    alias: pairing.alias,
    os: isActive ? normalizeOs(input.activeHubOs) : undefined,
    status: remotePhaseToLinkStatus(phase),
    path: linkStatus?.kind === "p2p" || pairing.mode === "direct"
      ? "direct"
      : linkStatus?.kind === "relay"
        ? "relay"
        : undefined,
    rttMs: linkStatus?.p2pInfo?.rttMs,
    reason: phase === "offline" || phase === "revoked" || phase === "connecting" ? detail : undefined,
    stopped: phase === "revoked" ? true : undefined,
    waitingCount: 0,
    runningCount: 0,
    via: pairing.mode === "iroh" ? "link" : "direct",
    deviceName: pairing.deviceName,
    deviceId: pairing.deviceId,
    pairedAt: pairing.pairedAt,
  };
}

/** Derives normalized multi-host list, active selection, and background waiting summaries. */
export function deriveMultiHostView(input: MultiHostInput): MultiHostView {
  const { connection, remote } = input;
  const desiredId = hostIdOfConnection(connection, remote);
  let hosts: HostSummary[];

  if (remote) {
    if (remote.hosts && remote.hosts.length > 0) {
      hosts = remote.hosts.map((h) => normalizeHostEntry(h, input, desiredId));
    } else {
      const fallback = fallbackRemoteHostFromSnapshot(remote, input, desiredId);
      hosts = fallback ? [fallback] : [];
    }
  } else if (connection?.hosts && connection.hosts.length > 0) {
    hosts = connection.hosts.map((h) => normalizeHostEntry(h, input, desiredId));
  } else if (connection?.mode === "remote") {
    const remoteHost = fallbackRemoteHostFromConnection(connection, input, desiredId);
    if (connection.bundledHub !== false) {
      const localHost = fallbackLocalHost(input, desiredId === "local");
      hosts = remoteHost ? [localHost, remoteHost] : [localHost];
    } else {
      hosts = remoteHost ? [remoteHost] : [];
    }
  } else {
    hosts = [fallbackLocalHost(input, true)];
  }

  const activeHost = hosts.find((h) => h.id === desiredId) ?? hosts[0];
  const activeHostId = activeHost?.id ?? desiredId;
  const otherWaitingHosts = hosts
    .filter((h) => h.id !== activeHostId && h.waitingCount > 0)
    .sort((a, b) => b.waitingCount - a.waitingCount);
  const totalOtherWaiting = otherWaitingHosts.reduce((sum, h) => sum + h.waitingCount, 0);

  return {
    hosts,
    activeHost,
    activeHostId,
    otherWaitingHosts,
    totalOtherWaiting,
    isMultiHost: hosts.length >= 2,
  };
}

export type ParkedHostSnapshot = {
  resources: Map<string, unknown>;
  plugins?: unknown;
  seq: number;
};

/** Stores parked per-host cache snapshots in memory for flicker-free host switching. */
export class HostSnapshotPark {
  private readonly park = new Map<string, ParkedHostSnapshot>();
  currentHostId: string | undefined;

  prune(validIds?: readonly string[]): void {
    if (!validIds) return;
    const keep = new Set(validIds);
    for (const id of this.park.keys()) {
      if (!keep.has(id)) this.park.delete(id);
    }
  }

  save(hostId: string, snapshot: ParkedHostSnapshot): void {
    if (!hostId || hostId === "unpaired") return;
    this.park.set(hostId, snapshot);
  }

  get(hostId: string): ParkedHostSnapshot | undefined {
    return this.park.get(hostId);
  }

  delete(hostId: string): void {
    this.park.delete(hostId);
  }

  clear(): void {
    this.park.clear();
  }
}

/** Derives a cache-isolation key that distinguishes re-pairings while ignoring mutable labels. */
export function hostCacheIdentity(
  connection?: ConnectionState,
  remote?: RemoteClientSnapshot,
): string {
  if (remote) {
    if (remote.activeHostId) return remote.activeHostId;
    return remote.pairing
      ? (remote.pairing.id ?? `${remote.pairing.deviceId}:${remote.pairing.pairedAt}`)
      : "unpaired";
  }
  if (connection) {
    if (connection.activeHostId) return connection.activeHostId;
    return connection.mode === "remote"
      ? `${connection.remote?.deviceId ?? "remote"}:${connection.remote?.pairedAt ?? ""}`
      : "local";
  }
  return "local";
}

