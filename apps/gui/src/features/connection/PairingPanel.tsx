import { lazy, Suspense, useEffect, useState, type FormEvent } from "react";
import type { ConnectionState, PairStep } from "../../bridge";
import { ErrorBox, Field, InfoTip } from "../../components";
import { CODE_STEPS, codeFailure, codeStepIndex, countdown, previewCode, type CodeFailure } from "../../lib/link";
import styles from "./Connection.module.css";

const LazyQrScannerModal = lazy(() =>
  import("../../remote/QrScannerModal").then((m) => ({ default: m.QrScannerModal })),
);

export type PairingPanelProps = {
  state: ConnectionState;
  canScanQr: boolean;
  onPairCode: (code: string, name: string) => Promise<void>;
  onSubscribePairStep: (listener: (step: PairStep) => void) => () => void;
  onCancel?: () => void;
};

export function PairingPanel({ state, canScanQr, onPairCode, onSubscribePairStep, onCancel }: PairingPanelProps) {
  const [code, setCode] = useState("");
  const [name, setName] = useState(state.defaultDeviceName);
  const [busy, setBusy] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [step, setStep] = useState<PairStep>();
  const [failure, setFailure] = useState<{ error: string; next: CodeFailure }>();
  const [now, setNow] = useState(() => new Date());

  useEffect(() => {
    setName((current) => current || state.defaultDeviceName);
  }, [state.defaultDeviceName]);

  // The preview counts down while a code is in the box.
  useEffect(() => {
    if (!code.trim()) return;
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, [code]);

  const preview = previewCode(code, now);

  async function pair(e: FormEvent) {
    e.preventDefault();
    if (!preview?.ok || busy) return;
    setBusy(true);
    setFailure(undefined);
    setStep(undefined);
    const off = onSubscribePairStep(setStep);
    try {
      await onPairCode(code.trim(), name.trim() || state.defaultDeviceName);
      setCode("");
    } catch (err) {
      const error = err instanceof Error ? err.message : String(err);
      setFailure({ error, next: codeFailure(error) });
    } finally {
      off();
      setStep(undefined);
      setBusy(false);
    }
  }

  const index = codeStepIndex(step);
  return (
    <div className={`setting-card ${styles.pairingWrap}`} data-section="join">
      <div className={styles.pairingHead}>
        <h3 className={`title-with-tip ${styles.pairingTitle}`}>
          配对新主机
          <InfoTip text="粘贴配对码即可加密连接，无需配置端口。" />
        </h3>
        {onCancel && (
          <button type="button" className="ghost small" disabled={busy} onClick={onCancel}>
            取消
          </button>
        )}
      </div>
      <form className="form conn-form" onSubmit={pair}>
        <ol className="guide-steps">
          <li>
            <div className="guide-step-title">
              在目标主机生成配对码
              <InfoTip text="在桌面端打开「设置 → 主机与连接 → 共享本机」生成；无界面主机运行 crossagents link on && crossagents link invite。" />
            </div>
          </li>
            <li>
              <div className="guide-step-title">{canScanQr ? "粘贴或扫码填入配对码" : "粘贴配对码"}</div>
              {canScanQr && (
                <div className={`row ${styles.scanRow}`}>
                  <button type="button" className="ghost small" disabled={busy} onClick={() => setScanning(true)}>
                    扫码填入配对码
                  </button>
                </div>
              )}
              <textarea
                data-field="code"
                className="mono code-input"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                placeholder="ca1-…"
                rows={3}
                spellCheck={false}
                autoComplete="off"
                disabled={busy}
                aria-label="配对码"
              />
              {preview && (
                <div className={`setting-hint code-preview ${preview.ok ? "ok" : "bad"}`} role="status" data-role="code-preview">
                  {preview.ok
                    ? `中心：${preview.host} · 还剩 ${countdown(preview.expires, now)} 过期 · ${preview.relay ? "经中继可外网连接" : "无中继：仅限局域网"}${preview.lan ? ` · ${preview.lan} 个局域网地址` : ""}`
                    : preview.error}
                </div>
              )}
            </li>
            <li>
              <div className="guide-step-title">
                给设备命名并连接
                <InfoTip text="显示在侧边栏和中心的「设备」页，之后可随时改名。" />
              </div>
              <div className="conn-row">
                <Field label="设备名称">
                  <input data-field="name" value={name} onChange={(e) => setName(e.target.value)} maxLength={64} disabled={busy} />
                </Field>
              </div>
            </li>
          </ol>
          {busy && (
            <div className="conn-steps" role="status">
              <div>{index >= 0 ? `第 ${index + 1} 步，共 ${CODE_STEPS.length} 步：${CODE_STEPS[index].label}` : "正在开始…"}</div>
              <ol>
                {CODE_STEPS.map((s, i) => (
                  <li key={s.key} className={i < index ? "done" : i === index ? "now" : ""}>
                    {s.label}
                  </li>
                ))}
              </ol>
            </div>
          )}
          {failure && (
            <>
              <ErrorBox error={failure.error} />
              <div className="notice">
                <strong>{failure.next.title}</strong>
                <div className="setting-hint">{failure.next.next}</div>
              </div>
            </>
          )}
          <div className="row">
            <button className="primary" type="submit" data-action="pair-code" disabled={busy || !preview?.ok}>
              {busy ? "连接中…" : "连接"}
            </button>
            {busy && <span className="setting-hint">首次连接可能需要几秒…</span>}
          </div>
        </form>
        {scanning && (
          <Suspense fallback={null}>
            <LazyQrScannerModal
              onClose={() => setScanning(false)}
              onScanned={(scanned) => {
                setScanning(false);
                setCode(scanned);
              }}
            />
          </Suspense>
        )}
    </div>
  );
}
