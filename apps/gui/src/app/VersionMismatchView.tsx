import { useState } from "react";
import { errorText } from "../lib/apiClient";
import type { VersionMismatch } from "../hubEvents";
import { getLocalHubBridge } from "../platform/bridge";
import styles from "./AppShell.module.css";

/** In place of every page while the hub speaks another API version: nothing else is safe to show. */
export function VersionMismatchView({ hub, gui }: VersionMismatch) {
  const localHub = getLocalHubBridge();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  const restartLocalHub = async () => {
    if (!localHub || busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await localHub.restart();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={styles.versionMismatch} role="alert">
      <h2>Hub 与客户端版本不匹配</h2>
      <p>
        当前 Hub 接口版本为 <code>{hub}</code>，本客户端要求 <code>{gui}</code>。为避免数据读写异常，客户端已暂停连接。
      </p>
      {localHub ? (
        <>
          <div className="row">
            <button type="button" className="primary" disabled={busy} onClick={() => void restartLocalHub()}>
              {busy ? "正在重启并升级本机 Hub…" : "重启并升级本机 Hub"}
            </button>
          </div>
          {error && <p className={styles.versionMismatchError}>{error}</p>}
          <p className="muted small">
            若当前连接的是远程 Hub，请在该 Hub 所在机器上升级并重启 Hub（<code>crossagents hub start</code>），完成后这里会自动重连。
          </p>
        </>
      ) : (
        <p>请将目标 Hub 与本客户端更新到同一版本并重启 Hub（<code>crossagents hub start</code>），完成后这里会自动重连。</p>
      )}
    </div>
  );
}
