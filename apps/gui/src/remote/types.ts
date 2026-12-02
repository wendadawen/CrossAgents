import type { HostSummary } from "../state/hostTypes";

export interface PairingRecord {
  /** Stable unique profile id for Multi-Hub storage. */
  id?: string;
  /** Canonical Hub identity from `/v1/info` (`hub_id`), used for deduplication. */
  hubId?: string;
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

export type ActiveLinkKind = "p2p" | "relay" | "direct";

export interface LinkStatus {
  kind: ActiveLinkKind;
  p2pState: "idle" | "connecting" | "active" | "fallback";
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
  clientName?: string;
  linkStatus?: LinkStatus;
  connectedRelay?: string;
  revokedNotice?: string;
}
