import { lazy, Suspense, useCallback, useEffect, useState, type FormEvent } from "react";
import { X } from "lucide-react";
import type { PairStep, RemotePairingRecord } from "../../bridge";
import { refusalHint } from "../../lib/errors";
import { CODE_STEPS, codeFailure, codeStepIndex, countdown, previewCode, type CodeFailure } from "../../lib/link";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePlatform } from "../../platform";
import { closeAddHostModal, useAddHostModalOpen } from "./hostStore";
import styles from "./AddHostModal.module.css";

const LazyPairingGate = lazy(() =>
  import("../../remote/PairingGate").then((m) => ({ default: m.PairingGate })),
);

export type AddHostModalProps = {
  /** Mobile / web pairing callback supplied by the root shell when `can.pairing` is true. */
  onPairRecord?: (record: RemotePairingRecord) => void | Promise<void>;
};

/** In-app modal for pairing an additional host on desktop or mobile without leaving the workspace. */
export function AddHostModal({ onPairRecord }: AddHostModalProps) {
  const open = useAddHostModalOpen();
  const { input, can } = usePlatform();
  const touch = input === "touch";

  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [defaultName, setDefaultName] = useState("CrossAgents");
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<PairStep>();
  const [failure, setFailure] = useState<{ error: string; next: CodeFailure }>();
  const [now, setNow] = useState(() => new Date());

  const close = useCallback(() => {
    if (busy) return;
    setCode("");
    setFailure(undefined);
    setStep(undefined);
    closeAddHostModal();
  }, [busy]);

  useBackHandler(open && !busy, close);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        e.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, busy, close]);

  useEffect(() => {
    if (!open || can.pairing) return;
    const conn = window.crossagents?.connection;
    if (!conn) return;
    let alive = true;
    void conn.get().then(
      (state) => {
        if (!alive) return;
        const fallback = state.defaultDeviceName || "CrossAgents";
        setDefaultName(fallback);
        setName((cur) => cur || fallback);
      },
      () => {},
    );
    return () => {
      alive = false;
    };
  }, [open, can.pairing]);

  useEffect(() => {
    if (!open || !code.trim()) return;
    const timer = window.setInterval(() => setNow(new Date()), 1000);
    return () => window.clearInterval(timer);
  }, [open, code]);

  if (!open) return null;

  if (can.pairing && onPairRecord) {
    return (
      <div className={styles.overlay} role="dialog" aria-modal="true" aria-label="配对新主机">
        <div className={styles.scrim} onClick={close} aria-hidden="true" />
        <div className={styles.mobileSheet}>
          <Suspense fallback={<div className={styles.loading}>正在加载…</div>}>
            <LazyPairingGate adding onCancel={close} onPaired={onPairRecord} />
          </Suspense>
        </div>
      </div>
    );
  }

  const conn = window.crossagents?.connection;
  const preview = previewCode(code, now);
  const stepIdx = codeStepIndex(step);

  async function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (!conn || !preview?.ok || busy) return;
    setBusy(true);
    setFailure(undefined);
    setStep(undefined);
    const off = conn.onPairStep(setStep);
    try {
      await conn.pairCode(code.trim(), name.trim() || defaultName);
      setCode("");
      setStep(undefined);
      setFailure(undefined);
      closeAddHostModal();
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      const error = refusalHint(raw) ?? raw;
      setFailure({ error, next: codeFailure(error) });
    } finally {
      off();
      setStep(undefined);
      setBusy(false);
    }
  }

  return (
    <div className={styles.overlay} role="dialog" aria-modal="true" aria-label="配对新主机">
      <div className={styles.scrim} onClick={close} aria-hidden="true" />
      <div className={styles.dialog}>
        <div className={styles.head}>
          <h2 className={styles.title}>配对新主机</h2>
          <button
            type="button"
            className={styles.closeBtn}
            onClick={close}
            disabled={busy}
            aria-label="关闭"
            title="关闭"
          >
            <X size={16} />
          </button>
        </div>

        {!conn ? (
          <p className={styles.noticeText}>请使用桌面端或移动端 App 配对主机。</p>
        ) : (
          <form className={styles.form} onSubmit={onSubmit}>
            <label className={styles.field}>
              <span className={styles.label}>配对码</span>
              <textarea
                className={styles.codeInput}
                value={code}
                onChange={(e) => {
                  setCode(e.target.value);
                  setFailure(undefined);
                }}
                placeholder="ca1-…"
                rows={3}
                spellCheck={false}
                autoComplete="off"
                autoFocus={!touch}
                disabled={busy}
              />
            </label>

            {preview && (
              <div
                className={`${styles.preview} ${preview.ok ? styles.previewOk : styles.previewBad}`}
                role="status"
              >
                {preview.ok
                  ? `${preview.host} · ${countdown(preview.expires, now)} 后过期 · ${
                      preview.relay ? "中继可用" : "仅局域网"
                    }`
                  : preview.error}
              </div>
            )}

            <label className={styles.field}>
              <span className={styles.label}>设备名称</span>
              <input
                className={styles.textInput}
                value={name}
                onChange={(e) => setName(e.target.value)}
                maxLength={64}
                disabled={busy}
              />
            </label>

            {busy && (
              <div className={styles.steps} role="status">
                <div className={styles.stepLead}>
                  {stepIdx >= 0
                    ? `第 ${stepIdx + 1}/${CODE_STEPS.length} 步：${CODE_STEPS[stepIdx].label}`
                    : "正在连接…"}
                </div>
                <ol className={styles.stepList}>
                  {CODE_STEPS.map((s, i) => (
                    <li
                      key={s.key}
                      className={
                        i < stepIdx ? styles.stepDone : i === stepIdx ? styles.stepNow : styles.stepIdle
                      }
                    >
                      {s.label}
                    </li>
                  ))}
                </ol>
              </div>
            )}

            {failure && (
              <div className={styles.errorBox} role="alert">
                <div className={styles.errorTitle}>{failure.next.title}</div>
                <div className={styles.errorMsg}>{failure.error}</div>
                <div className={styles.errorHint}>{failure.next.next}</div>
              </div>
            )}

            <div className={styles.actions}>
              <button type="button" className={styles.cancelBtn} onClick={close} disabled={busy}>
                取消
              </button>
              <button
                type="submit"
                className={styles.submitBtn}
                disabled={busy || !preview?.ok}
              >
                {busy ? "连接中…" : "连接"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
