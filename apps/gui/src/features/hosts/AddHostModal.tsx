import { lazy, Suspense, useCallback, useEffect } from "react";
import { X } from "lucide-react";
import type { RemotePairingRecord } from "../../bridge";
import { refusalHint } from "../../lib/errors";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePairingCode } from "../../lib/usePairingCode";
import { usePlatform } from "../../platform";
import { getConnectionBridge, getRemoteClient } from "../../platform/bridge";
import { PairingCodeForm } from "../../ui/PairingCodeForm";
import styles from "./AddHostModal.module.css";
import { closeAddHostModal, useAddHostModalOpen } from "./hostStore";

const LazyPairingGate = lazy(() =>
  import("../../remote/PairingGate").then((m) => ({ default: m.PairingGate })),
);

export type AddHostModalProps = {
  /** Mobile / web pairing callback supplied by the root shell when `can.pairing` is true. */
  onPairRecord?: (record: RemotePairingRecord) => void | Promise<void>;
};

const NOOP_UNSUB = () => () => {};

/** In-app modal for pairing an additional host on desktop or mobile without leaving the workspace. */
export function AddHostModal({ onPairRecord }: AddHostModalProps) {
  const open = useAddHostModalOpen();
  const { input, can } = usePlatform();
  const touch = input === "touch";
  const conn = getConnectionBridge();
  const remote = getRemoteClient();
  const pairRecord = onPairRecord ?? (remote ? (record: RemotePairingRecord) => remote.pairWithRecord(record) : undefined);

  const state = usePairingCode({
    active: open,
    onPairCode: async (code) => {
      if (!conn) return;
      await conn.pairCode(code);
    },
    onSubscribePairStep: conn ? conn.onPairStep : NOOP_UNSUB,
    onSuccess: closeAddHostModal,
    formatError: (raw) => refusalHint(raw) ?? raw,
  });

  const { busy, reset } = state;

  const close = useCallback(() => {
    if (busy) return;
    reset();
    closeAddHostModal();
  }, [busy, reset]);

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

  if (!open) return null;

  if (can.pairing && pairRecord) {
    return (
      <div className={styles.overlay} role="dialog" aria-modal="true" aria-label="连接新 Hub">
        <div className={styles.scrim} onClick={close} aria-hidden="true" />
        <div className={styles.mobileSheet}>
          <Suspense fallback={<div className={styles.loading}>正在加载…</div>}>
            <LazyPairingGate adding onCancel={close} onPaired={pairRecord} />
          </Suspense>
        </div>
      </div>
    );
  }

  return (
    <div className={styles.overlay} role="dialog" aria-modal="true" aria-label="连接新 Hub">
      <div className={styles.scrim} onClick={close} aria-hidden="true" />
      <div className={styles.dialog}>
        <div className={styles.head}>
          <h2 className={styles.title}>连接新 Hub</h2>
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
          <p className={styles.noticeText}>请使用桌面端或手机 App 连接 Hub。</p>
        ) : (
          <PairingCodeForm state={state} variant="modal" autoFocus={!touch} onCancel={close} modalClasses={styles} />
        )}
      </div>
    </div>
  );
}
