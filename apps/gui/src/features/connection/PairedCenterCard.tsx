import type { ConnectionState } from "../../bridge";
import { ErrorBox, SettingLabel } from "../../components";
import { targetWords } from "../../lib/connection";
import { nodeStatusChip } from "./model";

export type PairedCenterCardProps = {
  state: ConnectionState;
  paired: NonNullable<ConnectionState["remote"]>;
  isPairingClient: boolean;
  hasShareNodeToggle: boolean;
  busy: boolean;
  forgetArmed: boolean;
  actionError?: string;
  onUseLocal: () => void;
  onUseRemote: () => void;
  onReconnect: () => void;
  onToggleShareNode: (enabled: boolean) => void;
  onForgetClick: () => void;
};

export function PairedCenterCard({
  state,
  paired,
  isPairingClient,
  hasShareNodeToggle,
  busy,
  forgetArmed,
  actionError,
  onUseLocal,
  onUseRemote,
  onReconnect,
  onToggleShareNode,
  onForgetClick,
}: PairedCenterCardProps) {
  const statusBadge = state.mode === "remote" ? nodeStatusChip(state.nodeStatus) : undefined;
  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>已配对的中心</h2>
      </div>
      <div className="setting-card">
        <div className="setting-line">
          <div>
            <div className="setting-label">所在机器</div>
            <div className="setting-hint mono">
              {targetWords(paired.target)}
              {paired.via === "direct" ? " · HTTPS 直连" : " · 配对码（内置打洞）"}
            </div>
          </div>
        </div>
        {!isPairingClient && (
          <>
            <div className="setting-line">
              <SettingLabel
                label="切回本机"
                hint={state.bundledHub ? "切换回本机中心，将重新加载界面。" : "此安装包未附带中心，仅可连接远程中心。"}
              />
              <button disabled={busy || state.mode === "local" || !state.bundledHub} onClick={onUseLocal}>
                切回本机
              </button>
            </div>
            <div className="setting-line">
              <SettingLabel
                label={`连到 ${targetWords(paired.target)}`}
                hint="切换回这台中心，将重新加载界面。"
              />
              <button disabled={busy || state.mode === "remote"} onClick={onUseRemote}>
                连到 {targetWords(paired.target)}
              </button>
            </div>
          </>
        )}
        <div className="setting-line">
          <SettingLabel label="重新连接" hint="断开或中心刚重启时立即重连。" />
          <button disabled={busy || state.mode === "local"} onClick={onReconnect}>
            重新连接
          </button>
        </div>
        {hasShareNodeToggle && (
          <div className="setting-line">
            <div>
              <SettingLabel
                label="把这台电脑作为执行节点"
                hint="开启后自动接入本机已安装的 CLI，无需手动启动节点。"
              />
              {state.mode === "remote" && (state.nodeStatus === "unsupported" || state.nodeStatus === "missing") && (
                <div className="setting-hint">
                  {state.nodeStatus === "unsupported" && <strong>中心版本偏旧，请先将中心更新到最新版。</strong>}
                  {state.nodeStatus === "missing" && <strong>当前安装包未附带节点程序，请重新安装正式版。</strong>}
                </div>
              )}
            </div>
            <div className="row">
              {statusBadge && <span className={`chip small ${statusBadge.toneClass}`}>{statusBadge.label}</span>}
              <button disabled={busy} onClick={() => onToggleShareNode(!(state.shareNode ?? true))}>
                {(state.shareNode ?? true) ? "关闭" : "开启"}
              </button>
            </div>
          </div>
        )}
        <div className="setting-line">
          <SettingLabel
            label="忘记这台中心"
            hint={`只移除本机配对；如需吊销，请前往中心「设备」页或运行 crossagents device revoke ${paired.deviceName}。`}
          />
          <button
            type="button"
            className={`ghost small danger ${forgetArmed ? "armed" : ""}`}
            data-action="forget"
            disabled={busy}
            onClick={onForgetClick}
          >
            {forgetArmed ? "再点一次忘记" : "忘记"}
          </button>
        </div>
      </div>
      {actionError && <ErrorBox error={actionError} />}
    </section>
  );
}
