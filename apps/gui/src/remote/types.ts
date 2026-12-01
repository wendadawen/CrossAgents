import type { HostSummary } from "../hostTypes";

export interface PairingRecord {
  /** Stable unique profile id for Multi-Hub storage (defaults to `deviceId` during migration). */
  id?: string;
  /** Optional user-defined nickname for this host. */
  alias?: string;
  mode: "iroh" | "direct";
  // iroh fields
  endpoint?: string;
  relay?: string | null;
  customRelay?: boolean;
  addrs?: string[];
  // direct HTTPS fallback fields
  baseUrl?: string;
  // shared identity
  host: string;
  deviceId: string;
  deviceName: string;
  token: string;
  level?: string;
  pairedAt: string;
}

export interface HubStore {
  activeId: string;
  hubs: PairingRecord[];
}

export interface InvitePreview {
  ok: boolean;
  error?: string;
  host?: string;
  expires?: number;
  has_relay?: boolean;
  relay?: string | null;
  custom_relay?: boolean;
  lan_addrs?: number;
}

export type RemotePhase = "unpaired" | "connecting" | "connected" | "offline" | "revoked";

export interface WebRtcInfo {
  rttMs: number;
  localType: string;
  remoteType: string;
  ipFamily: "IPv6" | "IPv4" | "unknown";
  hubCandidates: string[];
  connectedAt: number;
}

export type ActiveLinkKind = "p2p" | "relay" | "direct";

export interface LinkStatus {
  kind: ActiveLinkKind;
  p2pState: "idle" | "connecting" | "active" | "fallback";
  p2pInfo?: WebRtcInfo;
  p2pNote?: string;
}

export interface RelayDiagItem {
  url: string;
  host: string;
  httpOk: boolean;
  httpMs: number;
  httpDetail: string;
  wsOk: boolean;
  wsMs: number;
  wsDetail: string;
}

export interface RemoteClientSnapshot {
  platform: "android" | "web";
  phase: RemotePhase;
  detail: string;
  pairing: PairingRecord | null;
  activeHostId?: string;
  hosts?: HostSummary[];
  linkStatus?: LinkStatus;
  connectedRelay?: string;
  revokedNotice?: string;
}
