// The shell's banners (页面组合：取数据在这里，Banner 本身只吃 props)。只在断开、有更新时出现。
import { useState } from "react";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { forgetPairing, reconnectNow } from "../lib/connectionActions";
import { useActivityReport, useUpdateState } from "../lib/updates";
import { readyText } from "../lib/autoUpdate";
import { formatApkSize } from "../remote/androidUpdater";
import { restartHub, useHubControl } from "../lib/hubControl";
import { staleHubText } from "../features/settings";
import { useHubInfo } from "../hub";
import { navigate } from "../router";
import styles from "./FreshStartBanner.module.css";
import { closeFreshStart, ellipsizeMiddle, isFreshStartClosed, splitFreshStart } from "./freshStart";
import { Banner } from "../ui/Banner";
import { Button } from "../ui/Button";

export function ConnectionBanner() {
  const snap = useRemoteSnapshot();
  const [closed, setClosed] = useState<string>();
  if (!snap || snap.phase === "connected" || snap.phase === "unpaired") return null;
  const key = `${snap.phase}:${snap.detail}`;
  if (closed === key) return null;

  if (snap.phase === "revoked") {
    return (
      <Banner tone="error" actions={<Button size="sm" variant="ghost" onClick={forgetPairing}>重新配对</Button>}>
        {snap.detail || "设备授权已被中心吊销"}
      </Banner>
    );
  }
  if (snap.phase === "offline") {
    return (
      <Banner
        tone="error"
        actions={<Button size="sm" variant="ghost" onClick={reconnectNow}>重连</Button>}
        onClose={() => setClosed(key)}
      >
        {snap.detail || "与中心连接中断"}
      </Banner>
    );
  }
  return <Banner onClose={() => setClosed(key)}>{snap.detail || "正在连接中心…"}</Banner>;
}

export function UpdateBanner() {
  const [state] = useUpdateState();
  const snap = useRemoteSnapshot();
  const [dismissedKey, setDismissedKey] = useState<string>();
  const [installError, setInstallError] = useState<string>();
  const updates = window.crossagents?.updates;
  const isAndroid = snap?.platform === "android";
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
      <Banner
        actions={
          <>
            <Button size="sm" variant="ghost" onClick={() => setDismissedKey(key)}>稍后</Button>
            <Button size="sm" variant="primary" onClick={() => (updates?.download ? updates.download() : void triggerInstall())}>立即更新</Button>
          </>
        }
      >
        发现新版本 v{state.version}
        {sizeText ? `（${sizeText}）` : ""}
      </Banner>
    );
  }

  if (state.state === "downloading") {
    return (
      <Banner progress={state.percent}>
        {isAndroid ? `正在下载更新 v${state.version}（${state.percent}%）` : `正在后台下载新版本 v${state.version}（${state.percent}%）`}
      </Banner>
    );
  }

  if (state.state === "installing") return <Banner>正在安装 v{state.version}，即将自动重启…</Banner>;

  if (state.state === "ready" && !isAndroid && typeof state.restart_in === "number") {
    return (
      <Banner
        actions={
          <>
            <Button size="sm" variant="ghost" onClick={() => updates?.snooze?.()}>稍后</Button>
            <Button size="sm" variant="primary" onClick={() => void triggerInstall()}>立即重启</Button>
          </>
        }
      >
        {installError ? `安装失败：${installError}` : readyText(state)}
      </Banner>
    );
  }

  if (state.state === "ready") {
    const key = `ready:${state.version}`;
    if (!state.permission_needed && !installError && dismissedKey === key) return null;
    return (
      <Banner
        actions={
          <>
            {!state.permission_needed && <Button size="sm" variant="ghost" onClick={() => setDismissedKey(key)}>稍后</Button>}
            <Button size="sm" variant="primary" onClick={() => void triggerInstall()}>
              {isAndroid ? (state.permission_needed ? "去开启" : "立即安装") : "重启更新"}
            </Button>
          </>
        }
      >
        {installError
          ? `安装失败：${installError}`
          : state.permission_needed
            ? "请允许安装未知来源应用，返回后自动安装"
            : isAndroid
              ? `新版本 v${state.version} 已就绪`
              : readyText(state)}
      </Banner>
    );
  }

  if (state.state === "error" && isAndroid) {
    const key = `error:${state.checked_at}`;
    if (dismissedKey === key) return null;
    return (
      <Banner
        tone="error"
        actions={<Button size="sm" variant="ghost" onClick={() => void updates?.check()}>重试</Button>}
        onClose={() => setDismissedKey(key)}
      >
        更新出错：{state.message}
      </Banner>
    );
  }

  return null;
}

/** The hub that is running is older than this window: some calls will not be understood. */
export function HubStaleBanner() {
  const { status, local, busy } = useHubControl();
  const text = local ? staleHubText(status) : null;
  if (!text) return null;
  return (
    <Banner
      tone="error"
      actions={<Button size="sm" variant="ghost" disabled={busy !== undefined} onClick={() => void restartHub()}>{busy === "restart" ? "重启中…" : "重启换新"}</Button>}
    >
      {text}
    </Banner>
  );
}

/** 干净重来：hub 发现老数据，整个挪走了；账号要重新登录。关掉后同一个备份路径不再提示。 */
export function FreshStartBanner() {
  const text = useHubInfo().data?.fresh_start;
  const [closed, setClosed] = useState<string>();
  if (!text || closed === text || isFreshStartClosed(text)) return null;
  const { before, path, after } = splitFreshStart(text);
  return (
    <Banner
      actions={<Button size="sm" variant="primary" onClick={() => navigate("settings", "services")}>去登录</Button>}
      onClose={() => {
        closeFreshStart(text);
        setClosed(text);
      }}
    >
      <span className={styles.text}>
        {before}
        {path ? <span title={path}>{ellipsizeMiddle(path)}</span> : null}
        {after}
      </span>
    </Banner>
  );
}
