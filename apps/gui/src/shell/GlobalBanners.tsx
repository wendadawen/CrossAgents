import { useState } from "react";
import { AlertTriangle, Download, RefreshCw, X } from "lucide-react";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { useActivityReport, useUpdateState } from "../lib/updates";
import { readyText } from "../lib/autoUpdate";
import { formatApkSize } from "../remote/androidUpdater";

export function GlobalConnectionBanner() {
  const client = window.crossagents?.remoteClient;
  const snap = useRemoteSnapshot();

  if (!client || !snap || snap.phase === "connected" || snap.phase === "unpaired") {
    return null;
  }

  const isRevoked = snap.phase === "revoked";
  const isOffline = snap.phase === "offline";
  const toneClass = isRevoked ? "danger" : isOffline ? "warn" : "connecting";

  return (
    <div className={`ca-global-banner ${toneClass}`} role="status">
      <span className="ca-global-banner-text">
        {snap.detail || (isRevoked ? "设备授权已被中心吊销" : isOffline ? "与中心连接中断" : "正在连接中心…")}
      </span>
      {isRevoked ? (
        <button
          type="button"
          className="ghost small"
          onClick={() => void window.crossagents?.connection?.forget()}
        >
          重新配对
        </button>
      ) : isOffline ? (
        <button
          type="button"
          className="ghost small"
          onClick={() => void client.reconnectNow()}
        >
          <RefreshCw size={12} />
          重连
        </button>
      ) : null}
    </div>
  );
}

export function GlobalUpdateBanner() {
  const [state] = useUpdateState();
  const [dismissedKey, setDismissedKey] = useState<string>();
  const [installError, setInstallError] = useState<string>();
  const updates = window.crossagents?.updates;
  const isAndroid = window.crossagents?.remoteClient?.platform === "android";
  useActivityReport(state);

  if (!state) return null;

  async function triggerInstall() {
    if (!updates) return;
    setInstallError(undefined);
    try {
      await updates.install();
    } catch (err) {
      setInstallError(err instanceof Error ? err.message : String(err));
    }
  }

  if (state.state === "available") {
    const key = `available:${state.version}`;
    if (dismissedKey === key) return null;
    const sizeText = formatApkSize(state.size);
    return (
      <div className="ca-update-banner" role="status">
        <div className="ca-update-row">
          <Download size={14} className="ca-update-icon" />
          <span className="ca-update-text">
            发现新版本 v{state.version}
            {sizeText ? `（${sizeText}）` : ""}
          </span>
          <div className="ca-update-actions">
            <button type="button" className="ghost small" onClick={() => setDismissedKey(key)}>
              稍后
            </button>
            <button
              type="button"
              className="primary small"
              onClick={() => (updates?.download ? updates.download() : void triggerInstall())}
            >
              立即更新
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (state.state === "downloading") {
    return (
      <div className="ca-update-banner" role="status">
        <div className="ca-update-row">
          <Download size={14} className="ca-update-icon" />
          <span className="ca-update-text">
            {isAndroid
              ? `正在下载更新 v${state.version}（${state.percent}%）`
              : `正在后台下载新版本 v${state.version}（${state.percent}%）`}
          </span>
        </div>
        <div className="ca-update-progress" aria-hidden="true">
          <div className="ca-update-fill" style={{ width: `${state.percent}%` }} />
        </div>
      </div>
    );
  }

  if (state.state === "installing") {
    return (
      <div className="ca-update-banner" role="status">
        <div className="ca-update-row">
          <RefreshCw size={14} className="ca-update-icon" />
          <span className="ca-update-text">正在安装 v{state.version}，即将自动重启…</span>
        </div>
      </div>
    );
  }

  if (state.state === "ready" && !isAndroid && typeof state.restart_in === "number") {
    return (
      <div className="ca-update-banner" role="status">
        <div className="ca-update-row">
          <RefreshCw size={14} className="ca-update-icon" />
          <span className="ca-update-text">{installError ? `安装失败：${installError}` : readyText(state)}</span>
          <div className="ca-update-actions">
            <button type="button" className="ghost small" onClick={() => updates?.snooze?.()}>
              稍后
            </button>
            <button type="button" className="primary small" onClick={() => void triggerInstall()}>
              立即重启
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (state.state === "ready") {
    const key = `ready:${state.version}`;
    if (!state.permission_needed && !installError && dismissedKey === key) return null;
    return (
      <div className="ca-update-banner" role="status">
        <div className="ca-update-row">
          <Download size={14} className="ca-update-icon" />
          <span className="ca-update-text">
            {installError
              ? `安装失败：${installError}`
              : state.permission_needed
                ? "请允许安装未知来源应用，返回后自动安装"
                : isAndroid
                  ? `新版本 v${state.version} 已就绪`
                  : readyText(state)}
          </span>
          <div className="ca-update-actions">
            {!state.permission_needed && (
              <button type="button" className="ghost small" onClick={() => setDismissedKey(key)}>
                稍后
              </button>
            )}
            <button
              type="button"
              className="primary small"
              onClick={() => void triggerInstall()}
            >
              {isAndroid ? (state.permission_needed ? "去开启" : "立即安装") : "重启更新"}
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (state.state === "error" && isAndroid) {
    const key = `error:${state.checked_at}`;
    if (dismissedKey === key) return null;
    return (
      <div className="ca-update-banner error" role="status">
        <div className="ca-update-row">
          <AlertTriangle size={14} className="ca-update-icon" />
          <span className="ca-update-text">更新出错：{state.message}</span>
          <div className="ca-update-actions">
            <button type="button" className="ghost small" onClick={() => void updates?.check()}>
              重试
            </button>
            <button
              type="button"
              className="ghost icon small"
              onClick={() => setDismissedKey(key)}
              aria-label="关闭提示"
            >
              <X size={14} />
            </button>
          </div>
        </div>
      </div>
    );
  }

  return null;
}
