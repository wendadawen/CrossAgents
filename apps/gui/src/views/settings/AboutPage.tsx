import { useEffect, useState } from "react";
import type { UpdateMirrorConfig, UpdateMirrorMode } from "../../lib/updateMirror";
import { useConnectionStatus } from "../../hubEvents";
import { useHubInfo } from "../../state/hub";
import { buildTag } from "../../lib/build";
import { isImeEvent } from "../../lib/ime";
import { useUpdateState } from "../../lib/updates";
import { getRemoteClient, getUpdatesBridge } from "../../platform/bridge";
import { formatApkSize } from "../../remote/androidUpdater";
import { SettingLabel } from "../../ui";
import styles from "../Settings.module.css";

/** What this window and the hub were built from, and the GUI's own update. */
export function AboutPage() {
  const status = useConnectionStatus();
  const hub = useHubInfo().data;
  const page = __BUILD__;
  return (
    <section className="settings-section">
      <div className="setting-card">
        <div className="setting-line">
          <SettingLabel label="界面" hint="当前客户端版本" />
          <span className="mono">
            {buildTag(page)}
            {page.dev && <span className="chip small">dev</span>}
          </span>
        </div>
        <div className="setting-line">
          <div>
            <div className="setting-label">hub</div>
            <div className="setting-hint mono">{hub ? hub.home : status === "connected" ? "…" : "未连接"}</div>
          </div>
          {hub && (
            <span className="mono">
              {buildTag(hub)}
              {hub.debug && <span className="chip small">dev</span>}
            </span>
          )}
        </div>
      </div>
      <UpdateCard />
    </section>
  );
}

/** Checks for, downloads and installs a newer GUI; the next launch then upgrades the local hub. */
function UpdateCard() {
  const bridge = getUpdatesBridge();
  const isAndroid = getRemoteClient()?.platform === "android";
  const [state, setState] = useUpdateState();
  const [installError, setInstallError] = useState<string>();
  const [mirrorCfg, setMirrorCfg] = useState<UpdateMirrorConfig>();
  const [customDraft, setCustomDraft] = useState("");
  const [mirrorSaving, setMirrorSaving] = useState(false);
  const [mirrorError, setMirrorError] = useState<string>();
  const [autoInstall, setAutoInstall] = useState<boolean>();

  useEffect(() => {
    if (!bridge?.getAutoInstall) return;
    let live = true;
    void bridge.getAutoInstall().then((on) => live && setAutoInstall(on), () => {});
    return () => { live = false; };
  }, [bridge]);

  useEffect(() => {
    if (!bridge?.getMirrorConfig) return;
    let live = true;
    void bridge.getMirrorConfig().then(
      (cfg) => { if (live) { setMirrorCfg(cfg); setCustomDraft(cfg.customUrl); } },
      () => {},
    );
    return () => { live = false; };
  }, [bridge]);

  if (state === undefined) return null;
  const at = (iso: string) => new Date(iso).toLocaleString("zh-CN", { hour12: false });
  const triggerInstall = () => {
    setInstallError(undefined);
    void Promise.resolve(bridge?.install()).catch((err) => setInstallError(err instanceof Error ? err.message : String(err)));
  };
  let text: string;
  let action: { label: string; run: () => void; primary?: boolean } | undefined;
  const check = { label: "检查更新", run: () => void bridge?.check().then((next) => next && setState(next), () => {}) };
  const saveMirror = async (mode: UpdateMirrorMode, url: string) => {
    if (!bridge?.setMirrorConfig) return;
    setMirrorSaving(true);
    setMirrorError(undefined);
    try {
      const next = await bridge.setMirrorConfig(mode, url);
      setMirrorCfg(next);
      setCustomDraft(next.customUrl);
    } catch (err) {
      setMirrorError(err instanceof Error ? err.message : String(err));
    } finally {
      setMirrorSaving(false);
    }
  };
  switch (state?.state) {
    case "manual": text = state.reason; break;
    case undefined: text = "开发版与网页版不支持自动更新。"; break;
    case "idle": text = "尚未检查。"; action = check; break;
    case "checking": text = "正在检查…"; break;
    case "latest": text = `已是最新版本（${at(state.checked_at)} 检查）。`; action = check; break;
    case "available": {
      const sizeText = formatApkSize(state.size);
      text = `发现新版本 v${state.version}${sizeText ? `（${sizeText}）` : ""}。`;
      action = { label: "立即更新", run: () => (bridge?.download ? bridge.download() : triggerInstall()), primary: true };
      break;
    }
    case "downloading":
      text = isAndroid ? `正在下载 v${state.version}（${state.percent}%）…` : `发现 ${state.version}，正在后台下载（${state.percent}%）…`;
      break;
    case "installing": text = `正在安装 v${state.version}，即将重启…`; break;
    case "ready":
      if (isAndroid) {
        text = state.permission_needed ? "请允许安装未知来源应用，返回后自动继续。" : `v${state.version} 已下载，点击即可安装。`;
        action = { label: state.permission_needed ? "去开启权限" : "立即安装", run: triggerInstall, primary: true };
      } else {
        text = typeof state.restart_in === "number"
          ? `${state.version} 将在 ${state.restart_in} 秒后重启安装（后台会话不中断）。`
          : autoInstall
            ? `${state.version} 已就绪，空闲时自动重启安装（后台会话不中断）。`
            : `${state.version} 已就绪，重启后更新（后台会话不中断）。`;
        action = { label: "重启并安装", run: triggerInstall, primary: true };
      }
      break;
    case "error": text = `更新出错（${at(state.checked_at)}）：${state.message}`; action = { label: "重试", run: check.run }; break;
  }
  const updateHint = isAndroid ? "启动时自动检查更新，点击即可下载安装。" : state && state.state !== "manual" ? "启动时与每 20 分钟自动检查，也可在托盘菜单手动检查。" : undefined;
  return (
    <div className="setting-card">
      <div className="setting-line">
        <div>
          <SettingLabel label="更新" hint={updateHint} />
          <div className="setting-hint">{installError || text}</div>
        </div>
        {action && <button className={action.primary ? "primary small" : "ghost small"} onClick={action.run}>{action.label}</button>}
      </div>
      {autoInstall !== undefined && bridge?.setAutoInstall && state !== null && state.state !== "manual" && (
        <div className="setting-line">
          <SettingLabel label="自动安装更新" hint="下载好后，在你几分钟没有操作时自动重启安装，退出应用时也会安装。" />
          <button
            type="button" role="switch" aria-checked={autoInstall} aria-label="自动安装更新"
            className={`toggle${autoInstall ? " on" : ""}`}
            onClick={() => {
              const next = !autoInstall;
              setAutoInstall(next);
              void bridge.setAutoInstall?.(next).then(setAutoInstall, () => setAutoInstall(!next));
            }}
          ><span /></button>
        </div>
      )}
      {mirrorCfg && bridge?.setMirrorConfig && state !== null && state.state !== "manual" && (
        <div className={`setting-line ${styles.mirrorLine}`}>
          <div className={styles.mirrorMain}>
            <SettingLabel label="下载加速" hint="优先通过国内镜像加速，失败自动回退 GitHub；安装包仍经签名/校验验证。" />
            {mirrorCfg.mode === "custom" && (
              <div className={`row ${styles.mirrorForm}`}>
                <input
                  value={customDraft} onChange={(e) => setCustomDraft(e.target.value)}
                  placeholder="https://镜像域名/" className={styles.mirrorInput} disabled={mirrorSaving}
                  onKeyDown={(e) => { if (e.key === "Enter" && !isImeEvent(e)) { e.preventDefault(); void saveMirror("custom", customDraft); } }}
                />
                <button type="button" className="ghost small" disabled={mirrorSaving || !customDraft.trim()} onClick={() => void saveMirror("custom", customDraft)}>
                  {mirrorSaving ? "保存中…" : "保存"}
                </button>
              </div>
            )}
            {mirrorError && <div className="setting-hint danger">{mirrorError}</div>}
          </div>
          <select
            value={mirrorCfg.mode} disabled={mirrorSaving} className={styles.mirrorSelect} aria-label="更新下载加速模式"
            onChange={(e) => {
              const nextMode = e.target.value as UpdateMirrorMode;
              if (nextMode === "custom" && !customDraft.trim()) { setMirrorError(undefined); setMirrorCfg({ ...mirrorCfg, mode: "custom" }); return; }
              void saveMirror(nextMode, customDraft);
            }}
          >
            <option value="auto">自动加速（国内镜像优先）</option>
            <option value="direct">直连 GitHub</option>
            <option value="custom">自定义镜像</option>
          </select>
        </div>
      )}
    </div>
  );
}
