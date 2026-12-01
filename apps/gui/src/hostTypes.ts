export type HubHostKind = "local" | "remote";
export type HostLinkStatus = "connected" | "connecting" | "offline" | "revoked";
export type HostOs = "macos" | "windows" | "linux";

export type HostSummary = {
  /** `"local"` for the desktop's own hub, or a stable unique id for each paired remote host. */
  id: string;
  kind: HubHostKind;
  /** Display name (custom alias if set, otherwise cleaned hostname without `.local`). */
  name: string;
  /** Raw host string from the hub or pairing record. */
  rawHost: string;
  /** Optional user-defined nickname. */
  alias?: string;
  os?: HostOs;
  status: HostLinkStatus;
  /** `"local"` for local hub, `"direct"` for P2P / direct HTTPS, `"relay"` for relayed link. */
  path?: "local" | "direct" | "relay";
  rttMs?: number;
  reason?: string;
  stopped?: boolean;
  /** Real-time count of items waiting for the user (approvals + questions) on this host. */
  waitingCount: number;
  /** Real-time count of active running tasks/agents on this host. */
  runningCount: number;
  via?: "link" | "direct";
  deviceName?: string;
  deviceId?: string;
  pairedAt?: string;
};
