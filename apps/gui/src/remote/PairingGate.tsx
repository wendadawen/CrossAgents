import { useEffect, useState } from "react";
import { Activity, AlertTriangle, Clipboard, Globe, QrCode, Share, ShieldCheck, X } from "lucide-react";
import { BrandMark } from "../ui/Marks";
import { InfoTip } from "../ui";
import { UpdateBanner } from "../app/BannersPage";
import { isIOS, isStandalonePwa } from "./push";
import { QrScannerModal } from "./QrScannerModal";
import { decodeInviteLocal, detectClientOs, redeemInviteWasm, runRelayDiagnostics } from "./transport";
import type { InvitePreview, PairingRecord, RelayDiagItem } from "./types";

function relayHostLabel(url?: string | null): string {
  if (!url) return "";
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function PairingGate({
  onPaired,
  adding = false,
  onCancel,
  revokedNotice,
  onDismissRevokedNotice,
}: {
  onPaired: (record: PairingRecord) => void | Promise<void>;
  adding?: boolean;
  onCancel?: () => void;
  revokedNotice?: string;
  onDismissRevokedNotice?: () => void;
}) {
  const os = detectClientOs();
  const defaultDeviceName = os === "android" ? "我的 Android" : os === "ios" ? "我的 iPhone" : "我的浏览器";
  const [mode, setMode] = useState<"iroh" | "direct">("iroh");
  const [code, setCode] = useState("");
  const [deviceName, setDeviceName] = useState(defaultDeviceName);
  const [preview, setPreview] = useState<InvitePreview | null>(null);
  const [scanning, setScanning] = useState(false);

  const [directUrl, setDirectUrl] = useState("");
  const [directToken, setDirectToken] = useState("");

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagItems, setDiagItems] = useState<RelayDiagItem[] | null>(null);

  const needsHomeScreen = !adding && isIOS() && !isStandalonePwa();

  useEffect(() => {
    if (!code.trim()) {
      setPreview(null);
      return;
    }
    let cancelled = false;
    void decodeInviteLocal(code).then((res) => {
      if (!cancelled) setPreview(res);
    });
    return () => {
      cancelled = true;
    };
  }, [code]);

  const expired = Boolean(preview?.ok && preview.expires && preview.expires * 1000 <= Date.now());
  const canPairIroh = !busy && Boolean(preview?.ok) && !expired;

  async function pairByCode(rawCode?: string) {
    const targetCode = (rawCode ?? code).trim();
    if (!targetCode || busy) return;
    setBusy(true);
    setError(undefined);
    try {
      const record = await redeemInviteWasm(targetCode, deviceName);
      await onPaired(record);
      if (adding) onCancel?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function pairDirect() {
    if (busy) return;
    const url = directUrl.trim().replace(/\/+$/, "");
    const token = directToken.trim();
    if (!url.startsWith("https://") && !url.startsWith("http://")) {
      setError("请输入完整的 https:// 主机地址");
      return;
    }
    if (!token) {
      setError("请输入设备 Token（cad_...）");
      return;
    }
    let host = url;
    try {
      host = new URL(url).host;
    } catch {
      // ignore
    }
    setBusy(true);
    setError(undefined);
    try {
      await onPaired({
        mode: "direct",
        baseUrl: url,
        host,
        deviceId: "direct-client",
        deviceName: deviceName.trim() || defaultDeviceName,
        token,
        pairedAt: new Date().toISOString(),
      });
      if (adding) onCancel?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="pairing-gate">
      <div className="pairing-gate-inner">
        {adding ? (
          <div className="pairing-card-head">
            <span>添加新主机</span>
            {onCancel && (
              <button type="button" className="ghost small" disabled={busy} onClick={onCancel}>
                <X size={15} />
                取消
              </button>
            )}
          </div>
        ) : (
          <>
            <div className="pairing-hero">
              <img src="./icon-192.png" alt="CrossAgents" className="pairing-hero-icon" />
              <div className="pairing-hero-title-row">
                <BrandMark size={20} />
                <h1>CrossAgents</h1>
              </div>
              <p className="pairing-hero-sub">远程控制你的多机 Agent 团队</p>
            </div>

            <UpdateBanner />
          </>
        )}

        {revokedNotice && (
          <div className="chip danger pairing-preview-chip" role="alert">
            <AlertTriangle size={15} />
            <span>{revokedNotice}</span>
            {onDismissRevokedNotice && (
              <button type="button" className="ghost icon" aria-label="关闭通知" onClick={onDismissRevokedNotice}>
                <X size={14} />
              </button>
            )}
          </div>
        )}

        {needsHomeScreen && (
          <div className="pairing-ios-tip">
            <Share size={17} style={{ color: "var(--accent-text)", flex: "none", marginTop: 2 }} />
            <div>
              <strong>建议先「添加到主屏幕」再配对</strong>
              <div>点 Safari 底部「分享」→「添加到主屏幕」，即可全屏使用并开启锁屏推送。</div>
            </div>
          </div>
        )}

        <div className="segmented pairing-mode-tabs" role="tablist">
          <button type="button" className={mode === "iroh" ? "active" : ""} onClick={() => setMode("iroh")}>
            扫码 / 配对码（推荐）
          </button>
          <button type="button" className={mode === "direct" ? "active" : ""} onClick={() => setMode("direct")}>
            HTTPS 直连（备选）
          </button>
        </div>

        {mode === "iroh" ? (
          <>
            <div className="setting-card pairing-card">
              <div className="pairing-card-head">
                <span className="title-with-tip">
                  扫码配对
                  <InfoTip text="在主机打开「设置 → 连接 → 共享本机」生成配对二维码；无界面主机运行 crossagents link invite。" />
                </span>
              </div>
              <button type="button" className="primary pairing-main-btn" disabled={busy} onClick={() => setScanning(true)}>
                <QrCode size={18} />
                扫描配对二维码
              </button>
            </div>

            <div className="setting-card pairing-card">
              <div className="pairing-card-head">
                <span>或粘贴一次性配对码</span>
                <button
                  type="button"
                  className="ghost small"
                  disabled={busy}
                  onClick={async () => {
                    try {
                      const text = await navigator.clipboard.readText();
                      if (text) {
                        setCode(text.trim());
                        setError(undefined);
                      }
                    } catch {
                      setError("未授予剪贴板读取权限，请长按输入框手动粘贴。");
                    }
                  }}
                >
                  <Clipboard size={13} />
                  粘贴
                </button>
              </div>

              <textarea
                className="mono code-input"
                rows={3}
                placeholder="ca1-…"
                value={code}
                onChange={(e) => {
                  setCode(e.target.value);
                  setError(undefined);
                }}
                disabled={busy}
              />

              {preview && (
                <div className={`chip ${preview.ok && !expired ? "ok" : "danger"} pairing-preview-chip`}>
                  <ShieldCheck size={14} style={{ flex: "none" }} />
                  <span>
                    {preview.ok
                      ? expired
                        ? `主机 ${preview.host} 的配对码已过期，请重新生成`
                        : `目标主机：${preview.host} · ${
                            preview.relay
                              ? `中继 ${relayHostLabel(preview.relay)}`
                              : preview.has_relay
                                ? "端到端加密中继可用"
                                : "自动选择加密中继"
                          }`
                      : preview.error}
                  </span>
                </div>
              )}

              <label className="field">
                <span>这台设备的名字</span>
                <input
                  value={deviceName}
                  onChange={(e) => setDeviceName(e.target.value)}
                  maxLength={48}
                  disabled={busy}
                />
              </label>

              {error && <div className="error">{error}</div>}

              <button type="button" className="primary pairing-main-btn" disabled={!canPairIroh} onClick={() => void pairByCode()}>
                {busy ? "正在建立加密配对…" : "配对并连接"}
              </button>

              <button
                type="button"
                className="ghost pairing-main-btn"
                disabled={diagBusy}
                onClick={async () => {
                  setDiagBusy(true);
                  try {
                    setDiagItems(await runRelayDiagnostics(preview?.relay));
                  } finally {
                    setDiagBusy(false);
                  }
                }}
              >
                <Activity size={14} />
                {diagBusy ? "正在测试中继连通性…" : "测试中继连通性"}
              </button>

              {diagItems && (
                <div className="pairing-diag-box mono">
                  {diagItems.map((item) => (
                    <div key={item.url} className="pairing-diag-item">
                      <div className="pairing-diag-host">{item.host}</div>
                      <div style={{ color: item.wsOk ? "var(--ok-text)" : "var(--danger-text)" }}>
                        HTTPS {item.httpOk ? `${item.httpMs}ms` : item.httpDetail} · WSS{" "}
                        {item.wsOk ? `${item.wsMs}ms (${item.wsDetail})` : item.wsDetail}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </>
        ) : (
          <div className="setting-card pairing-card">
            <div className="pairing-card-head">
              <span className="title-with-tip">
                HTTPS 直连配置
                <InfoTip text="适用于已配置反代 HTTPS 域名或开放端口 HTTPS 直连的场景。" />
              </span>
            </div>
            <label className="field">
              <span>主机 HTTPS 地址</span>
              <input
                className="mono"
                placeholder="https://hub.example.com"
                value={directUrl}
                onChange={(e) => setDirectUrl(e.target.value)}
                disabled={busy}
              />
            </label>
            <label className="field">
              <span>设备 Token</span>
              <input
                className="mono"
                type="password"
                placeholder="cad_..."
                value={directToken}
                onChange={(e) => setDirectToken(e.target.value)}
                disabled={busy}
              />
            </label>
            <label className="field">
              <span>这台设备的名字</span>
              <input value={deviceName} onChange={(e) => setDeviceName(e.target.value)} maxLength={48} disabled={busy} />
            </label>
            {error && <div className="error">{error}</div>}
            <button type="button" className="primary pairing-main-btn" disabled={busy} onClick={() => void pairDirect()}>
              <Globe size={16} />
              {busy ? "正在连接…" : "连接主机"}
            </button>
          </div>
        )}
      </div>

      {scanning && (
        <QrScannerModal
          onClose={() => setScanning(false)}
          onScanned={(scanned) => {
            setScanning(false);
            setCode(scanned);
            setError(undefined);
            void pairByCode(scanned);
          }}
        />
      )}
    </div>
  );
}
