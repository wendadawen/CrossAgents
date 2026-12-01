// 设置 → 设备 (docs/SECURITY-MODEL.md): pure, tested in devices.test.ts.
//
// The hub answers `GET /v1/devices` oldest first and hard-deletes revoked devices. Nodes already
// render in the Nodes section, so the paired devices list keeps only active client devices in the
// hub's order.

import type { Device } from "@bindings/Device";
import type { DeviceKind } from "@bindings/DeviceKind";
import type { DeviceLevel } from "@bindings/DeviceLevel";

/** How a device's kind reads: a client uses the API, a node only its own channel (B1). */
export const KIND_LABELS: Record<DeviceKind, string> = { client: "客户端", node: "节点" };

/** The three levels of a credential, in the hub's own words (docs/SECURITY-MODEL.md). */
export const LEVEL_LABELS: Record<DeviceLevel, string> = { read: "只读", write: "读写", admin: "管理" };

/** Paired client devices as the page shows them: exclude nodes (already in Nodes) and any stale
 * revoked rows, keeping the hub's order. */
export function sortDevices(devices: readonly Device[]): Device[] {
  return devices.filter((d) => !d.revoked_at && d.kind !== "node");
}

/** A device seen within this long counts as online. */
export const ONLINE_WITHIN_MS = 5 * 60_000;

/** Online: the hub saw it (any authenticated request) in the last five minutes. */
export function isOnline(device: Pick<Device, "last_seen_at" | "revoked_at">, now: number = Date.now()): boolean {
  if (device.revoked_at || !device.last_seen_at) return false;
  const seen = Date.parse(device.last_seen_at);
  return Number.isFinite(seen) && now - seen <= ONLINE_WITHIN_MS;
}

/** The hint under a device with no recorded system. */
export const OS_UNKNOWN_HINT = "系统未知，下次连上会补";

/** Whether `device` is the one this window connected as (remote mode only). */
export const isThisWindow = (device: Pick<Device, "id">, remoteDeviceId?: string): boolean => !!remoteDeviceId && device.id === remoteDeviceId;
