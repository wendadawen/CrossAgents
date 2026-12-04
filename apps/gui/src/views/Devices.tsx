// 设置 → 我的Hub: the selected Hub, and the clients it has authorized.
// Reading the list is read; renaming the Hub or revoking a client is admin, so a credential too
// weak to do that greys only the buttons and says which level is missing.

import { useState, type FormEvent } from "react";
import { ErrorBox, InfoTip, SettingLabel } from "../ui";
import settingsStyles from "./Settings.module.css";
import { isThisWindow } from "../lib/devices";
import { OsIcon } from "../ui/OsIcon";
import { useOperation } from "../lib/features";
import { isImeEvent } from "../lib/ime";
import { useAutoFocus } from "../platform/input";
import { DeviceRow } from "./DeviceRow";
import { useDevicesData } from "./useDevicesData";

export function DevicesPage() {
  const { devices, hub, thisDevice, error, editingHub, setEditingHub, saveHubName, setDeviceLevel, revokeDevice } = useDevicesData();
  const revoke = useOperation("devices.revoke");
  const refused = revoke.refused ? revoke.reason : undefined;
  const list = devices.data ?? [];
  const now = Date.now();

  return (
    <>
      <div className={`setting-card ${settingsStyles.hubCard}`}>
        <div className="setting-line device-row" data-role="hub">
          <div className="device-name">
            {editingHub ? (
              <InlineNameForm
                initial={hub?.machine?.hostname ?? ""}
                placeholder="Hub 名称"
                allowEmpty
                onSave={saveHubName}
                onCancel={() => setEditingHub(false)}
              />
            ) : (
              <div className="setting-label">
                <OsIcon os={hub?.machine?.os} size={16} />
                {hub?.machine?.hostname || "未命名 Hub"}
                <span className="chip small ok">当前 Hub</span>
              </div>
            )}
            {!hub?.machine && <div className="setting-hint">{hub ? "未上报所在机器" : "读取中…"}</div>}
          </div>
          {!editingHub && (
            <div className={`row ${settingsStyles.deviceActions}`}>
              <button
                type="button"
                className="ghost small"
                disabled={!!refused}
                title={refused ?? "修改 Hub 名称（留空恢复系统机器名）"}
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
        <div className="row">
          <span className="chip small warn" role="status">需要管理员权限</span>
          <InfoTip label="权限说明" text={`需要管理员权限才能修改 Hub 名称或吊销客户端（${refused}）。`} />
        </div>
      )}
      <section className="settings-section" data-section="clients">
        <div className="settings-head">
          <h2>连接的客户端</h2>
        </div>
        {devices.data === undefined ? null : !list.length ? (
          <div className="setting-card">
            <div className="setting-line">
              <SettingLabel
                label="暂无已授权客户端"
                hint="通过下方「共享 Hub」邀请客户端连接当前 Hub。"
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
      </section>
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
    <form className={settingsStyles.inlineRename} onSubmit={(e) => void submit(e)}>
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
      {allowEmpty && <InfoTip text="留空恢复默认机器名。" />}
      <button type="submit" className="primary small" disabled={saving || (!allowEmpty && !draft.trim())}>
        {saving ? "保存中…" : "保存"}
      </button>
      <button type="button" className="ghost small" disabled={saving} onClick={onCancel}>
        取消
      </button>
    </form>
  );
}
