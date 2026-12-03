import { useState } from "react";
import type { Device } from "@bindings/Device";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import { isOnline, LEVEL_LABELS, OS_UNKNOWN_HINT } from "../lib/devices";
import { full, when } from "../lib/time";
import { OsIcon, osName } from "../ui/OsIcon";
import { useArmed } from "../lib/useArmed";
import settingsStyles from "./Settings.module.css";

/** One paired client device: what it is, what it may do, when it was made and last seen. */
export function DeviceRow({
  device,
  refused,
  onLevel,
  onRevoke,
  now,
  thisWindow,
}: {
  device: Device;
  refused?: string;
  onLevel: (device: Device, level: DeviceLevel) => Promise<void>;
  onRevoke: (device: Device) => void;
  now: number;
  thisWindow: boolean;
}) {
  const remove = useArmed();
  const [savingLevel, setSavingLevel] = useState(false);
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
        <div className="setting-label">
          <span title={device.os ? osName(device.os) : OS_UNKNOWN_HINT}>
            <OsIcon os={device.os} size={15} />
          </span>
          {device.name}
          {thisWindow && <span className="chip small accent">当前客户端</span>}
          <span className={`chip small ${device.level === "admin" ? "accent" : ""}`}>{LEVEL_LABELS[device.level]}</span>
        </div>
        <div className={settingsStyles.deviceTimes}>
          <span className={`setting-hint ${settingsStyles.devicePresence}`} data-online={isOnline(device, now)}>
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
      <div className={`row ${settingsStyles.deviceActions}`}>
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
        <button
          type="button"
          data-action="revoke"
          className={`ghost small danger ${remove.armed ? "armed" : ""}`}
          disabled={!!refused || thisWindow}
          title={thisWindow ? "当前正在使用的客户端" : refused ?? "立即失效该客户端凭据"}
          onClick={() => remove.click(() => onRevoke(device))}
        >
          {remove.armed ? "再点一次吊销" : "吊销"}
        </button>
      </div>
    </div>
  );
}
