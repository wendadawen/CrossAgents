import { useEffect, useState } from "react";
import type { UpdateMirrorConfig, UpdateMirrorMode } from "../../lib/updateMirror";
import { useConnectionStatus } from "../../hubEvents";
import { useHubInfo } from "../../state/hub";
import { buildTag } from "../../lib/build";
import { isImeEvent } from "../../lib/ime";
import { useUpdateState } from "../../lib/updates";
import { getRemoteClient, getUpdatesBridge } from "../../platform/bridge";
import { formatApkSize } from "../../remote/androidUpdater";
import { Icon, OneLine } from "../../ui";
import { SettingRow } from "../../ui/SettingRow";
import styles from "../Settings.module.css";

/** What this window and the hub were built from, and the GUI's own update. */
export function AboutPage() {
  const status = useConnectionStatus();
  const { data: hub, error: hubError } = useHubInfo();
  const page = __BUILD__;
  return (
    <section className="settings-section">
      <div className="setting-card">
        <SettingRow
          label="界面"
          value={{ kind: "mono", text: buildTag(page), badge: page.dev && <span className="chip small">dev</span>, placement: "end" }}
        />
        <SettingRow
          label="Hub"
          value={status === "connected" && hub
            ? { kind: "mono", text: buildTag(hub), badge: hub.debug && <span className="chip small">dev</span>, placement: "end" }
            : { kind: "status", content: <span className="muted">{status === "connected" ? (hubError ? "版本未知" : "读取中…") : status === "connecting" ? "连接中…" : "未连接"}</span>, placement: "end" }}
        />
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

  useEffect(() => { setInstallError(undefined); }, [state?.state]);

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
  const triggerInstall = () => {
    setInstallError(undefined);
    void Promise.resolve(bridge?.install()).catch((err) => setInstallError(err instanceof Error ? err.message : String(err)));
  };
  let text: string;
  let tip: string | undefined;
  let updateError: string | undefined;
  let action: { label: string; run: () => void; primary?: boolean } | undefined;
  const check = { label: "检查更新", run: () => {
    setInstallError(undefined);
    void bridge?.check().then((next) => next && setState(next), () => {});
  } };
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
    case "manual": text = "不支持自动更新"; tip = state.reason; break;
    case undefined: text = "不支持自动更新"; break;
    case "idle": text = "尚未检查"; action = check; break;
    case "checking": text = "正在检查…"; break;
    case "latest": text = "已是最新版本"; action = check; break;
    case "available": {
      const sizeText = formatApkSize(state.size);
      text = `v${state.version} 可更新`;
      tip = sizeText ? `安装包 ${sizeText}` : undefined;
      action = { label: "立即更新", run: () => (bridge?.download ? bridge.download() : triggerInstall()), primary: true };
      break;
    }
    case "downloading":
      text = `下载 v${state.version} · ${state.percent}%`;
      break;
    case "installing": text = `正在安装 v${state.version}…`; break;
    case "ready":
      if (isAndroid) {
        text = state.permission_needed ? "需要安装权限" : `v${state.version} 待安装`;
        if (state.permission_needed) tip = "请允许安装未知来源应用，返回后自动继续。";
        action = { label: state.permission_needed ? "去开启权限" : "立即安装", run: triggerInstall, primary: true };
      } else {
        text = typeof state.restart_in === "number"
          ? `v${state.version} · ${state.restart_in} 秒后安装`
          : autoInstall
            ? `v${state.version} 待自动安装`
            : `v${state.version} 待安装`;
        action = { label: "重启并安装", run: triggerInstall, primary: true };
      }
      break;
    case "error": text = "更新失败"; updateError = state.message; action = { label: "重试", run: check.run }; break;
  }
  const failure = installError || updateError;
  return (
    <div className="setting-card">
      <SettingRow
        label="更新"
        value={{ kind: "status", content: failure ? (
          <OneLine tone="danger" title={installError ? "安装失败" : text} icon={<Icon name="info" size={13} />}>{failure}</OneLine>
        ) : (
          <span role="status">{text}</span>
        ) }}
        descriptionTip={failure ? undefined : tip}
        control={action && <button className={action.primary ? "primary small" : "ghost small"} onClick={action.run}>{action.label}</button>}
      />
      {autoInstall !== undefined && bridge?.setAutoInstall && state !== null && state.state !== "manual" && (
        <SettingRow label="自动安装更新" descriptionTip="下载好后，在你几分钟没有操作时自动重启安装，退出应用时也会安装。"
          control={<button
            type="button" role="switch" aria-checked={autoInstall} aria-label="自动安装更新"
            className={`toggle${autoInstall ? " on" : ""}`}
            onClick={() => {
              const next = !autoInstall;
              setAutoInstall(next);
              void bridge.setAutoInstall?.(next).then(setAutoInstall, () => setAutoInstall(!next));
            }}
          ><span /></button>}
        />
      )}
      {mirrorCfg && bridge?.setMirrorConfig && state !== null && state.state !== "manual" && (
        <SettingRow
          label="下载加速"
          descriptionTip="优先通过国内镜像加速，失败自动回退 GitHub；安装包仍经签名/校验验证。"
          value={mirrorError ? { kind: "status", content: (
            <OneLine tone="danger" title="保存失败" icon={<Icon name="info" size={13} />}>{mirrorError}</OneLine>
          ) } : undefined}
          control={
            <>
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
            </>
          }
        />
      )}
    </div>
  );
}
