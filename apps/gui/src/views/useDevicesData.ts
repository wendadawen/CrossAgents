import { useEffect, useState } from "react";
import type { Device } from "@bindings/Device";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import { ApiError, api, errorText } from "../api";
import { onHubEvent } from "../hubEvents";
import { clearRefusals } from "../lib/features";
import { refreshConnectionState, useConnectionState } from "../lib/useConnection";
import { useHubInfo } from "../state/hub";
import { useSharedHubResource } from "../state/hubCacheStore";

export function useDevicesData() {
  const devices = useSharedHubResource(
    "devices",
    () => api.listDevices().then((r) => r.devices),
    (e) => e.type === "device.created" || e.type === "device.updated" || e.type === "device.revoked",
  );
  const [error, setError] = useState<string>();
  const [editingHub, setEditingHub] = useState(false);
  const hubInfo = useHubInfo();
  const conn = useConnectionState();
  const activeHost = conn?.hosts.find((h) => h.id === conn.activeHostId);
  const thisDevice = activeHost?.deviceId;

  useEffect(() => {
    if (!thisDevice) return;
    return onHubEvent((e) => {
      if (e.type === "device.updated" && e.data.device.id === thisDevice) {
        clearRefusals();
      }
    });
  }, [thisDevice]);

  async function saveHubName(next: string) {
    setError(undefined);
    try {
      await api.setHubName(next);
      hubInfo.reload();
      refreshConnectionState();
      setEditingHub(false);
    } catch (err) {
      if (!(err instanceof ApiError && err.status === 403)) setError(errorText(err));
    }
  }

  async function setDeviceLevel(device: Device, level: DeviceLevel) {
    if (level === device.level) return;
    setError(undefined);
    try {
      await api.setDeviceLevel(device.id, level);
      devices.reload();
    } catch (err) {
      if (!(err instanceof ApiError && err.status === 403)) setError(errorText(err));
    }
  }

  async function revokeDevice(device: Device) {
    setError(undefined);
    try {
      await api.revokeDevice(device.id);
      devices.reload();
    } catch (err) {
      if (!(err instanceof ApiError && err.status === 403)) setError(errorText(err));
    }
  }

  return {
    devices,
    hub: hubInfo.data,
    thisDevice,
    error,
    editingHub,
    setEditingHub,
    saveHubName,
    setDeviceLevel,
    revokeDevice,
  };
}
