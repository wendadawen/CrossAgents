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
import { useHubInfo } from "../hub";
import { useSharedHubResource } from "../hubCacheStore";
import { isOnline, isThisWindow, KIND_LABELS, LEVEL_LABELS, OS_UNKNOWN_HINT, sortDevices } from "../lib/devices";
import { OsIcon, osName } from "../osIcon";
import { useConnectionState } from "../lib/useConnection";
import { clearRefusals, useOperation } from "../lib/features";
import { isImeEvent } from "../lib/ime";
import { full, when } from "../lib/time";
import { useArmed } from "../parts";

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
  const thisDevice = activeHost?.kind === "remote" ? activeHost.deviceId : undefined;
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

  async function renameDeviceById(id: string, next: string): Promise<boolean> {
    setError(undefined);
    try {
      await api.renameDevice(id, next);
      devices.reload();
      return true;
    } catch (err) {
      if (!(err instanceof ApiError && err.status === 403)) setError(errorText(err));
      return false;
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
              hint={
                window.crossagents?.remoteClient
                  ? "在目标主机的「主机与连接」页生成配对码后即可配对。"
                  : "在「主机与连接 → 共享本机」生成配对码后即可配对。"
              }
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
              onRename={(next) => renameDeviceById(device.id, next)}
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
        autoFocus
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

/** One paired client device: what it is, what it may do, when it was made and last seen. */
function DeviceRow({
  device,
  refused,
  onLevel,
  onRename,
  onRevoke,
  now,
  thisWindow,
}: {
  device: Device;
  refused?: string;
  onLevel: (device: Device, level: DeviceLevel) => Promise<void>;
  onRename: (next: string) => Promise<boolean>;
  onRevoke: (device: Device) => void;
  now: number;
  thisWindow: boolean;
}) {
  const remove = useArmed();
  const [savingLevel, setSavingLevel] = useState(false);
  const [editing, setEditing] = useState(false);
  const changeLevel = async (next: DeviceLevel) => {
    setSavingLevel(true);
    try {
      await onLevel(device, next);
    } finally {
      setSavingLevel(false);
    }
  };
  return (
    <div className="setting-line device-row">
      <div className="device-name">
        {editing ? (
          <InlineNameForm
            initial={device.name}
            placeholder="设备名称"
            onSave={async (next) => {
              const ok = await onRename(next);
              if (ok) setEditing(false);
              return ok;
            }}
            onCancel={() => setEditing(false)}
          />
        ) : (
          <div className="setting-label">
            <span title={device.os ? osName(device.os) : OS_UNKNOWN_HINT}>
              <OsIcon os={device.os} size={15} />
            </span>
            {device.name}
            {thisWindow && <span className="chip small accent">这个窗口</span>}
            <span className="chip small">{KIND_LABELS[device.kind]}</span>
            <span className={`chip small ${device.level === "admin" ? "accent" : ""}`}>{LEVEL_LABELS[device.level]}</span>
          </div>
        )}
        <div className="device-times">
          <span className="setting-hint device-presence" data-online={isOnline(device, now)}>
            <span className={`dot ${isOnline(device, now) ? "ok" : ""}`} />
            {isOnline(device, now) ? "在线" : device.last_seen_at ? `离线 · ${when(device.last_seen_at)}` : "离线 · 从未连接"}
          </span>
          <span className="setting-hint" title={`创建于 ${full(device.created_at)}`}>
            创建 {when(device.created_at)}
          </span>
          <span className="setting-hint" title={device.last_seen_at ? `最后在线 ${full(device.last_seen_at)}` : "还没有连接过"}>
            最后在线 {device.last_seen_at ? when(device.last_seen_at) : "从未连接"}
          </span>
        </div>
      </div>
      {!editing && (
        <div className="row device-actions">
          <button
            type="button"
            className="ghost small"
            disabled={!!refused}
            title={refused ?? "修改设备名称"}
            onClick={() => setEditing(true)}
          >
            改名
          </button>
          {device.kind === "client" && (
            <select
              className="device-level-select"
              aria-label={`调整 ${device.name} 权限级别`}
              value={device.level}
              disabled={!!refused || savingLevel}
              title={refused ?? "管理级别可远程管账号、开终端、审批扩展"}
              onChange={(e) => void changeLevel(e.target.value as DeviceLevel)}
            >
              <option value="read">只读（read）</option>
              <option value="write">读写（write）</option>
              <option value="admin">管理（admin）</option>
            </select>
          )}
          <button
            type="button"
            data-action="revoke"
            className={`ghost small danger ${remove.armed ? "armed" : ""}`}
            disabled={!!refused || thisWindow}
            title={thisWindow ? "当前正在使用的设备" : refused ?? "立即失效该设备凭据"}
            onClick={() => remove.click(() => onRevoke(device))}
          >
            {remove.armed ? "再点一次吊销" : "吊销"}
          </button>
        </div>
      )}
    </div>
  );
}
