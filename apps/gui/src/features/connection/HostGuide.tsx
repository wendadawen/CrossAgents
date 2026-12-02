import { useEffect, useState } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import type { ConnectionState } from "../../bridge";
import { CopyButton, ErrorBox, Field, InfoTip, SettingLabel } from "../../components";
import { entranceWords, linkDetails } from "../../lib/link";
import { PairingQr } from "../../PairingQr";
import { inviteExpiryState, toneChipClass } from "./model";

export type HostGuideProps = {
  state: ConnectionState;
  linkSupported: { known: boolean; show: boolean };
  status?: LinkStatus;
  invite?: LinkInvite;
  inviteLevel: DeviceLevel;
  onInviteLevelChange: (level: DeviceLevel) => void;
  error?: string;
  busy: boolean;
  switchBusy?: boolean;
  onSwitchLocal?: () => void;
  relay: string;
  onRelayChange: (value: string) => void;
  advanced: boolean;
  onAdvancedChange: (checked: boolean) => void;
  details: boolean;
  onDetailsChange: (open: boolean) => void;
  onTurnOn: () => void;
  onTurnOff: () => void;
  onCreateInvite: () => void;
};

export function HostGuide({
  state,
  linkSupported,
  status,
  invite,
  inviteLevel,
  onInviteLevelChange,
  error,
  busy,
  switchBusy,
  onSwitchLocal,
  relay,
  onRelayChange,
  advanced,
  onAdvancedChange,
  details,
  onDetailsChange,
  onTurnOn,
  onTurnOff,
  onCreateInvite,
}: HostGuideProps) {
  const [showCode, setShowCode] = useState(false);
  const [now, setNow] = useState(() => new Date());

  useEffect(() => {
    setShowCode(false);
    setNow(new Date());
  }, [invite]);

  useEffect(() => {
    if (!invite) return;
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, [invite]);

  const activeHost = state.hosts.find((h) => h.id === state.activeHostId);
  if (activeHost?.kind === "remote") {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="setting-card">
          <div className="setting-line">
            <SettingLabel
              label="生成本机配对码"
              hint="需先切回本机，才能管理本机共享并生成配对码。"
            />
            {onSwitchLocal && (
              <button type="button" className="primary small" disabled={switchBusy} onClick={onSwitchLocal}>
                切回本机
              </button>
            )}
          </div>
        </div>
      </section>
    );
  }
  if (!state.bundledHub) {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">当前安装包未附带内置主机服务，请在目标主机上生成配对码后再连接。</div>
      </section>
    );
  }
  if (linkSupported.known && !linkSupported.show) {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">主机版本过旧，请升级后再试。</div>
      </section>
    );
  }

  const words = entranceWords(status);
  const detailRows = linkDetails(status);
  const on = !!status?.enabled;
  const running = status?.state === "online" || status?.state === "starting";
  const { left, expired } = inviteExpiryState(invite, now);
  const tone = toneChipClass(words.tone);

  return (
    <section className="settings-section" data-section="host">
      <div className="settings-head">
        <h2 className="title-with-tip">
          共享本机
          <InfoTip text="开启后可生成一次性配对码，其他设备无需配置端口即可连接。" />
        </h2>
      </div>
      <ErrorBox error={error} />
      <div className="setting-card">
        <ol className="guide-steps host-steps">
          <li className={status?.state === "online" ? "done" : "now"}>
            <div className="setting-line guide-line">
              <div>
                <div className="guide-step-title">
                  开启内置打洞 <span className={`chip small ${tone}`} data-role="entrance">{words.word}</span>
                </div>
                {words.detail && <div className="setting-hint">{words.detail}</div>}
              </div>
              <div className="row guide-actions">
                {!on ? (
                  <button className="primary" type="button" data-action="link-on" disabled={busy || !status} onClick={onTurnOn}>
                    开启
                  </button>
                ) : (
                  <>
                    <button type="button" data-action="link-restart" disabled={busy} onClick={onTurnOn} title="用现在的代理和中继设置重新开启">
                      重新开启
                    </button>
                    <button type="button" data-action="link-off" disabled={busy} onClick={onTurnOff}>
                      关闭
                    </button>
                  </>
                )}
              </div>
            </div>
            <details className="link-details" open={details} onToggle={(e) => onDetailsChange(e.currentTarget.open)}>
              <summary>详情</summary>
              {detailRows.length > 0 && (
                <dl className="link-detail-rows">
                  {detailRows.map((row) => (
                    <div key={row.label} title={row.title}>
                      <dt>{row.label}</dt>
                      <dd className={row.mono ? "mono" : undefined}>{row.value}</dd>
                    </div>
                  ))}
                </dl>
              )}
              <label className="field-check">
                <input type="checkbox" checked={advanced} onChange={(e) => onAdvancedChange(e.target.checked)} disabled={busy} />
                <span>自建中继</span>
                <InfoTip text={`填写自建 iroh-relay 地址后点「${on ? "重新开启" : "开启"}」生效。`} />
              </label>
              {advanced && (
                <Field label="中继地址（留空用公共中继）">
                  <input
                    data-field="relay"
                    value={relay}
                    onChange={(e) => onRelayChange(e.target.value)}
                    placeholder="https://relay.example.com"
                    disabled={busy}
                    autoComplete="off"
                  />
                </Field>
              )}
            </details>
          </li>
          <li className={!running ? "" : invite && !expired ? "done" : "now"}>
            <div className="setting-line guide-line">
              <div>
                <div className="guide-step-title">
                  生成配对码
                  <InfoTip text="一码一台，30 分钟内有效；主机重启后作废。" />
                </div>
                {(!running || status?.state === "starting") && (
                  <div className="setting-hint">
                    {!running ? "请先开启上一步。" : "中继连接中，当前仅限局域网。"}
                  </div>
                )}
              </div>
              <div className="row guide-actions">
                <div className="segmented small" role="group" aria-label="配对设备权限">
                  <button
                    type="button"
                    className={inviteLevel === "write" ? "active" : ""}
                    aria-pressed={inviteLevel === "write"}
                    disabled={busy}
                    onClick={() => onInviteLevelChange("write")}
                    title="日常使用：可发起会话与控制 agent"
                  >
                    读写
                  </button>
                  <button
                    type="button"
                    className={inviteLevel === "admin" ? "active" : ""}
                    aria-pressed={inviteLevel === "admin"}
                    disabled={busy}
                    onClick={() => onInviteLevelChange("admin")}
                    title="完整管理权限：可管账号、开终端、审批扩展"
                  >
                    管理
                  </button>
                </div>
                <button className={running && (!invite || expired) ? "primary" : ""} type="button" data-action="link-invite" disabled={busy || !running} onClick={onCreateInvite}>
                  {invite ? "再生成一个" : "生成配对码"}
                </button>
              </div>
            </div>
          </li>
          <li className={invite && !expired ? "now" : ""}>
            <div className="guide-step-title">
              扫码或复制配对码
              <InfoTip text="手机端扫码连接；电脑端在「设置 → 主机与连接」粘贴。" />
            </div>
            {invite && !expired ? (
              <div className="pairing-invite-layout">
                <PairingQr code={invite.code} />
                <div className="pairing-invite-body">
                  <div className={`code-box ${showCode ? "open" : ""}`} data-role="invite">
                    {showCode ? (
                      <textarea className="mono code-input" readOnly value={invite.code} rows={3} onFocus={(e) => e.currentTarget.select()} aria-label="配对码" />
                    ) : (
                      <code className="mono code-line" title={invite.code} aria-label="配对码">
                        {invite.code}
                      </code>
                    )}
                    <CopyButton className="copy" text={invite.code} label="复制" title="复制配对码" />
                    <button type="button" className="ghost small" data-action="code-toggle" onClick={() => setShowCode((v) => !v)}>
                      {showCode ? "收起" : "显示全部"}
                    </button>
                  </div>
                  <div className="setting-hint">
                    还剩 <strong>{left}</strong> 过期 · 单次有效
                  </div>
                </div>
              </div>
            ) : (
              expired && <div className="setting-hint">配对码已过期，请重新生成。</div>
            )}
          </li>
        </ol>
      </div>
    </section>
  );
}
