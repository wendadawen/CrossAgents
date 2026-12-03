import { useEffect, useRef, useState } from "react";
import type { RemoteClientBridge, RemoteClientSnapshot, RemoteRelayDiagItem } from "../../bridge";
import { SettingLabel } from "../../ui";
import styles from "./Connection.module.css";
import { p2pDiagView, relayHostLabel } from "./model";

export type RemoteTunnelDiagnosticsProps = {
  client: RemoteClientBridge;
  snapshot?: RemoteClientSnapshot;
};

export function RemoteTunnelDiagnostics({ client, snapshot }: RemoteTunnelDiagnosticsProps) {
  const snap = snapshot ?? client.getSnapshot();
  const mountedRef = useRef(true);
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagItems, setDiagItems] = useState<RemoteRelayDiagItem[] | null>(null);
  const [diagError, setDiagError] = useState<string>();
  const [pushEndpoint, setPushEndpoint] = useState<string | null>(null);
  const [pushBusy, setPushBusy] = useState(false);
  const [pushNote, setPushNote] = useState<string>();
  const [keepAlive, setKeepAlive] = useState(() => client.getKeepAliveConfig?.());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    setKeepAlive(client.getKeepAliveConfig?.());
  }, [client, snap]);

  useEffect(() => {
    const refresh = () => setKeepAlive(client.getKeepAliveConfig?.());
    const onVis = () => {
      if (document.visibilityState === "visible") refresh();
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [client]);

  useEffect(() => {
    let live = true;
    void client.getCurrentPushEndpoint().then(
      (ep) => {
        if (live) setPushEndpoint(ep);
      },
      (err) => {
        if (live) setPushNote(err instanceof Error ? err.message : String(err));
      },
    );
    return () => {
      live = false;
    };
  }, [client]);

  const pushSupport = client.getPushSupport();
  const isConnected = snap.phase === "connected";
  const ls = snap.linkStatus;
  const { badge: p2pBadge, toneClass: p2pTone, note: p2pNote } = p2pDiagView(ls);

  async function togglePush() {
    if (pushBusy || !isConnected) return;
    setPushBusy(true);
    setPushNote(undefined);
    try {
      if (pushEndpoint) {
        await client.disableWebPush();
        if (mountedRef.current) {
          setPushEndpoint(null);
          setPushNote("已关闭本机锁屏推送提醒。");
        }
      } else {
        const ep = await client.enableWebPush();
        if (mountedRef.current) {
          setPushEndpoint(ep);
          setPushNote("锁屏推送已开启！有待办审批或完成提醒时会自动推送。");
        }
      }
    } catch (err) {
      if (mountedRef.current) setPushNote(err instanceof Error ? err.message : String(err));
    } finally {
      if (mountedRef.current) setPushBusy(false);
    }
  }

  async function testPush() {
    if (pushBusy || !isConnected) return;
    setPushBusy(true);
    setPushNote(undefined);
    try {
      const res = await client.sendTestPush(pushEndpoint);
      if (mountedRef.current) {
        setPushNote(
          res.sent > 0 ? "测试推送已发出，请留意锁屏/顶部横幅通知。" : "推送未能送达，请确认该 Hub 所在机器能访问推送服务。",
        );
      }
    } catch (err) {
      if (mountedRef.current) setPushNote(err instanceof Error ? err.message : String(err));
    } finally {
      if (mountedRef.current) setPushBusy(false);
    }
  }

  return (
    <>
      <section className="settings-section" data-section="remote-diag">
        <div className="settings-head">
          <h2>传输与中继诊断</h2>
        </div>
        <div className="setting-card">
          {snap.pairing?.relay && (
            <div className="setting-line">
              <div>
                <div className="setting-label">当前中继节点</div>
                <div className="setting-hint mono">{relayHostLabel(snap.connectedRelay ?? snap.pairing.relay)}</div>
              </div>
              {p2pBadge && <span className={`chip small ${p2pTone}`}>{p2pBadge}</span>}
              {p2pNote && <div className="p2p-diag-note">{p2pNote}</div>}
            </div>
          )}
          <div className="setting-line">
            <SettingLabel
              label="中继连通性测试"
              hint="测量公共中继服务器的 HTTPS 与 WebSocket 延迟。"
            />
            <div className="row">
              <button
                type="button"
                disabled={diagBusy}
                onClick={async () => {
                  setDiagBusy(true);
                  setDiagError(undefined);
                  try {
                    const items = await client.runRelayDiagnostics(snap.pairing?.relay);
                    if (mountedRef.current) setDiagItems(items);
                  } catch (err) {
                    if (mountedRef.current) setDiagError(err instanceof Error ? err.message : String(err));
                  } finally {
                    if (mountedRef.current) setDiagBusy(false);
                  }
                }}
              >
                {diagBusy ? "测速中…" : "测试中继连通性"}
              </button>
            </div>
          </div>
          {diagError && (
            <div className="error" role="alert">
              {diagError}
            </div>
          )}
          {diagItems && (
            <div className={`pairing-diag-box mono ${styles.diagBox}`}>
              {diagItems.map((item) => (
                <div key={item.url} className="pairing-diag-item">
                  <div className="pairing-diag-host">{item.host}</div>
                  <div className={item.wsOk ? styles.diagOk : styles.diagBad}>
                    HTTPS {item.httpOk ? `${item.httpMs}ms` : item.httpDetail} · WSS{" "}
                    {item.wsOk ? `${item.wsMs}ms (${item.wsDetail})` : item.wsDetail}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </section>

      {client.platform === "android" && keepAlive?.supported && (
        <section className="settings-section" data-section="remote-keepalive">
          <div className="settings-head">
            <h2>后台保活</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <SettingLabel
                label="后台保活连接"
                hint="切到后台时通过常驻通知保持连接不断开；关闭后切后台可能断连。"
              />
              <button
                type="button"
                role="switch"
                aria-checked={keepAlive.enabled}
                aria-label="后台保活连接"
                className={`toggle${keepAlive.enabled ? " on" : ""}`}
                onClick={() => {
                  client.setKeepAliveEnabled?.(!keepAlive.enabled);
                  setKeepAlive(client.getKeepAliveConfig?.());
                }}
              >
                <span />
              </button>
            </div>
            <div className="setting-line">
              <SettingLabel
                label="系统省电白名单"
                hint="放行后台运行，小米/华为/OPPO/vivo 等系统建议开启。"
              />
              <div className="row">
                <span className={`chip small ${keepAlive.ignoringBatteryOptimizations ? "ok" : ""}`}>
                  {keepAlive.ignoringBatteryOptimizations ? "已放行" : "建议开启"}
                </span>
                {!keepAlive.ignoringBatteryOptimizations && (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => client.requestIgnoreBatteryOptimizations?.()}
                  >
                    去设置
                  </button>
                )}
              </div>
            </div>
          </div>
        </section>
      )}

      {client.platform === "web" && (
        <section className="settings-section" data-section="remote-push">
          <div className="settings-head">
            <h2>PWA 推送与更新</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <SettingLabel
                label="锁屏审批提醒（Web Push）"
                hint="后台或锁屏时接收待办审批与完成通知，仅发送提醒不泄露隐私。"
              />
              <span className={`chip small ${pushEndpoint ? "ok" : ""}`}>{pushEndpoint ? "已开启" : "未开启"}</span>
            </div>
            {!pushSupport.supported ? (
              <div className="notice">{pushSupport.reason}</div>
            ) : (
              <div className="setting-line">
                {pushNote ? <div className="setting-hint">{pushNote}</div> : <span className="spacer" />}
                <div className="row">
                  <button
                    type="button"
                    className={pushEndpoint ? undefined : "primary"}
                    disabled={pushBusy || !isConnected}
                    onClick={() => void togglePush()}
                  >
                    {pushBusy ? "处理中…" : pushEndpoint ? "关闭推送" : "开启推送"}
                  </button>
                  {pushEndpoint && (
                    <button type="button" disabled={pushBusy || !isConnected} onClick={() => void testPush()}>
                      发送测试通知
                    </button>
                  )}
                </div>
              </div>
            )}
            <div className="setting-line">
              <SettingLabel
                label="刷新前端缓存"
                hint="清空页面缓存并强制加载最新版本，已配对凭据保留。"
              />
              <button type="button" onClick={() => void client.forceRefreshPwa()}>
                强制更新前端
              </button>
            </div>
          </div>
        </section>
      )}
    </>
  );
}
