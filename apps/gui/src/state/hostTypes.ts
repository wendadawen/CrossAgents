export type HostLinkStatus = "connected" | "connecting" | "offline" | "revoked";
export type HostOs = "macos" | "windows" | "linux";

export type HostSummary = {
  /** Stable unique id for each connected host in the pool. */
  id: string;
  /** Canonical Hub identity from `/v1/info` (`hub_id`), used for deduplication. */
  hubId?: string;
  /** Canonical display name from Hub (cleaned hostname without `.local`/`.lan`). */
  name: string;
  /** Raw host string from the hub or pairing record. */
  rawHost: string;
  os?: HostOs;
  status: HostLinkStatus;
  /** `"direct"` for P2P / loopback / direct HTTPS, `"relay"` for relayed link. */
  path?: "direct" | "relay";
  rttMs?: number;
  reason?: string;
  stopped?: boolean;
  /** Real-time count of items waiting for the user (approvals + questions) on this host. */
  waitingCount: number;
  /** Real-time count of active running tasks/agents on this host. */
  runningCount: number;
  via: "link" | "direct";
  deviceName?: string;
  deviceId?: string;
  pairedAt?: string;
};
