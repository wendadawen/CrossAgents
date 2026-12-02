// 设置 → 设备 (docs/SECURITY-MODEL.md): the credentials the hub has issued, and revoking
// one. Reading the list is read; revoking is admin, so a credential too weak to revoke greys only
// the button and says which level is missing (the hub's own 403 message). The page and its entry
// stay as they are: the list is still worth seeing.

import { useEffect, useState, type FormEvent } from "react";
import type { Device } from "@bindings/Device";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import { ApiError, api, errorText } from "../api";
import { ErrorBox, SettingLabel } from "../ui";
import { onHubEvent } from "../hubEvents";
import { useHubInfo } from "../state/hub";
import "./Settings.module.css";
import { useSharedHubResource } from "../state/hubCacheStore";
import { isThisWindow, sortDevices } from "../lib/devices";
import { OsIcon } from "../ui/OsIcon";
import { useConnectionState } from "../lib/useConnection";
import { clearRefusals, useOperation } from "../lib/features";
import { isImeEvent } from "../lib/ime";
import { useAutoFocus } from "../platform/input";
import { DeviceRow } from "./DeviceRow";

export function DevicesPage() {
  // `device.created` / `device.updated` / `device.revoked` arrive for what another window (or
  // the CLI) did, so the list follows them without a reload.
  const devices = useSharedHubResource(
    "devices",
    () => api.listDevices().then((r) => r.devices),
    (e) => e.type === "device.created" || e.type === "device.updated" || e.type === "device.revoked",
  );
  // A 403 is kept by features.ts per operation (api.ts notes it): revoking, renaming, or changing level
  // needs admin, while the list above only needs read. So this greys the controls, never the entry.
  const revoke = useOperation("devices.revoke");
  const refused = revoke.refused ? revoke.reason : undefined;
  const [error, setError] = useState<string>();
  const [editingHub, setEditingHub] = useState(false);
  const list = sortDevices(devices.data ?? []);
  const hubInfo = useHubInfo();
  const hub = hubInfo.data;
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
  const now = Date.now();

  async function saveHubName(next: string) {
    setError(undefined);
    try {
      await api.setHubName(next);
      hubInfo.reload();
      void window.crossagents?.connection?.get().catch(() => {});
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
      // The 403's own reason is already on screen; anything else is an error to show.
      if (!(err instanceof ApiError && err.status === 403)) setError(errorText(err));
    }
  }

  return (
    <>
      <div className="setting-card">
        <div className="setting-line device-row hub-row" data-role="hub">
          <div className="device-name">
            {editingHub ? (
              <InlineNameForm
                initial={hub?.machine?.hostname ?? ""}
                placeholder="输入主机名称（留空恢复默认主机名）"
                allowEmpty
                onSave={saveHubName}
                onCancel={() => setEditingHub(false)}
              />
            ) : (
              <div className="setting-label">
                <OsIcon os={hub?.machine?.os} size={16} />
                {hub?.machine?.hostname || "当前主机"}
                <span className="chip small ok">当前主机</span>
              </div>
            )}
            {!hub?.machine && <div className="setting-hint">{hub ? "未上报所在机器" : "读取中…"}</div>}
          </div>
          {!editingHub && (
            <div className="row device-actions">
              <button
                type="button"
                className="ghost small"
                disabled={!!refused}
                title={refused ?? "修改主机名称（留空恢复系统主机名）"}
                onClick={() => setEditingHub(true)}
              >
                改名
              </button>
            </div>
          )}
        </div>
      </div>
      <ErrorBox error={devices.error ?? error} />
      {refused && (
        <div className="notice">需要管理权限才能修改或吊销设备（{refused}）。</div>
      )}
      {devices.data === undefined ? null : !list.length ? (
        <div className="setting-card">
          <div className="setting-line">
            <SettingLabel
              label="暂无已配对设备"
              hint="在下方「共享本机」生成配对码，或在目标主机生成配对码后即可配对。"
            />
          </div>
        </div>
      ) : (
        <div className="setting-card">
          {list.map((device) => (
            <DeviceRow
              key={device.id}
              device={device}
              refused={refused}
              onLevel={setDeviceLevel}
              onRevoke={revokeDevice}
              now={now}
              thisWindow={isThisWindow(device, thisDevice)}
            />
          ))}
        </div>
      )}
    </>
  );
}

function InlineNameForm({
  initial,
  placeholder,
  allowEmpty = false,
  onSave,
  onCancel,
}: {
  initial: string;
  placeholder?: string;
  allowEmpty?: boolean;
  onSave: (next: string) => Promise<boolean | void>;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState(initial);
  const [saving, setSaving] = useState(false);
  const canAutoFocus = useAutoFocus();

  async function submit(e: FormEvent) {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!allowEmpty && !trimmed) return;
    setSaving(true);
    try {
      await onSave(trimmed);
    } finally {
      setSaving(false);
    }
  }

  return (
    <form className="inline-rename" onSubmit={(e) => void submit(e)}>
      <input
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && !isImeEvent(e)) onCancel();
        }}
        placeholder={placeholder}
        maxLength={64}
        disabled={saving}
        aria-label="名称"
        autoFocus={canAutoFocus}
      />
      <button type="submit" className="primary small" disabled={saving || (!allowEmpty && !draft.trim())}>
        {saving ? "保存中…" : "保存"}
      </button>
      <button type="button" className="ghost small" disabled={saving} onClick={onCancel}>
        取消
      </button>
    </form>
  );
}
