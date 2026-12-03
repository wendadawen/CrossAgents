import { lazy, Suspense, useState } from "react";
import type { PairStep } from "../../bridge";
import { usePairingCode } from "../../lib/usePairingCode";
import { InfoTip } from "../../ui";
import { PairingCodeForm } from "../../ui/PairingCodeForm";
import styles from "./Connection.module.css";

const LazyQrScannerModal = lazy(() =>
  import("../../remote/QrScannerModal").then((m) => ({ default: m.QrScannerModal })),
);

export type PairingPanelProps = {
  canScanQr: boolean;
  onPairCode: (code: string) => Promise<void>;
  onSubscribePairStep: (listener: (step: PairStep) => void) => () => void;
  onCancel?: () => void;
};

export function PairingPanel({ canScanQr, onPairCode, onSubscribePairStep, onCancel }: PairingPanelProps) {
  const [scanning, setScanning] = useState(false);
  const state = usePairingCode({ onPairCode, onSubscribePairStep });

  return (
    <div className={`setting-card ${styles.pairingWrap}`} data-section="join">
      <div className={styles.pairingHead}>
        <h3 className={`title-with-tip ${styles.pairingTitle}`}>
          连接新 Hub
          <InfoTip text="粘贴配对码即可加密连接，无需配置端口；将自动使用当前客户端名称。" />
        </h3>
        {onCancel && (
          <button type="button" className="ghost small" disabled={state.busy} onClick={onCancel}>
            取消
          </button>
        )}
      </div>
      <PairingCodeForm
        state={state}
        variant="panel"
        canScanQr={canScanQr}
        beforeInput={
          canScanQr ? (
            <div className={`row ${styles.scanRow}`}>
              <button type="button" className="ghost small" disabled={state.busy} onClick={() => setScanning(true)}>
                扫码填入配对码
              </button>
            </div>
          ) : undefined
        }
      />
      {scanning && (
        <Suspense fallback={null}>
          <LazyQrScannerModal
            onClose={() => setScanning(false)}
            onScanned={(scanned) => {
              setScanning(false);
              state.setCode(scanned);
            }}
          />
        </Suspense>
      )}
    </div>
  );
}
