import { useEffect, useState, type ReactNode } from "react";
import type { HostSummary } from "../../state/hostTypes";
import { OsIcon } from "../../views/widgets/osIcon";
import { ErrorBox } from "../../ui";
import styles from "./Connection.module.css";
import { canReconnectHost, hostSecondaryText, hostStatusBadge } from "./model";

export type HostPoolCardProps = {
  hosts: readonly HostSummary[];
  activeHostId: string;
  busy: boolean;
  actionError?: string;
  pairingOpen: boolean;
  canTogglePairing: boolean;
  onTogglePairing: () => void;
  onSwitchHost: (hostId: string) => void;
  onReconnectHost: (hostId: string) => void;
  onForgetHost: (hostId: string) => void;
  pairingPanel?: ReactNode;
};

export function HostPoolCard({
  hosts,
  activeHostId,
  busy,
  actionError,
  pairingOpen,
  canTogglePairing,
  onTogglePairing,
  onSwitchHost,
  onReconnectHost,
  onForgetHost,
  pairingPanel,
}: HostPoolCardProps) {
  const [armedId, setArmedId] = useState<string | null>(null);

  useEffect(() => {
    if (!armedId) return;
    const timer = setTimeout(() => setArmedId(null), 3500);
    return () => clearTimeout(timer);
  }, [armedId]);

  return (
    <section className="settings-section" data-section="hosts">
      <div className="settings-head">
        <h2>已连接主机</h2>
        <div className="spacer" />
        {canTogglePairing && (
          <button
            type="button"
            className={pairingOpen ? "ghost small" : "primary small"}
            data-action="toggle-pairing"
            onClick={onTogglePairing}
          >
            {pairingOpen ? "收起配对" : "+ 配对新主机"}
          </button>
        )}
      </div>

      <div className="setting-card">
        {hosts.length === 0 ? (
          <div className="setting-line">
            <span className="setting-hint">尚未连接任何主机</span>
          </div>
        ) : (
          hosts.map((h) => {
            const isActive = h.id === activeHostId;
            const badge = hostStatusBadge(h);
            const detail = hostSecondaryText(h);
            const showReconnect = canReconnectHost(h);
            const isArmed = armedId === h.id;

            return (
              <div key={h.id} className="setting-line" data-host-id={h.id}>
                <div className={styles.hostMain}>
                  <OsIcon os={h.os ?? "other"} size={16} />
                  <div className={styles.hostIdentity}>
                    <div className={styles.hostTitleRow}>
                      <span className={styles.hostName}>{h.name}</span>
                      {isActive && <span className="chip small accent">当前</span>}
                      <span
                        className={`chip small ${badge.toneClass}`}
                        title={h.rttMs && h.rttMs > 0 ? `RTT ${h.rttMs}ms` : undefined}
                      >
                        {badge.label}
                      </span>
                      {h.waitingCount > 0 && (
                        <span className="chip small warn" title={`${h.waitingCount} 项待处理`}>
                          {h.waitingCount} 待处理
                        </span>
                      )}
                    </div>
                    {detail && <div className="setting-hint">{detail}</div>}
                  </div>
                </div>

                <div className={styles.hostActions}>
                  {!isActive && (
                    <button
                      type="button"
                      className="ghost small"
                      disabled={busy}
                      onClick={() => {
                        setArmedId(null);
                        onSwitchHost(h.id);
                      }}
                    >
                      切换
                    </button>
                  )}
                  {showReconnect && (
                    <button
                      type="button"
                      className="ghost small"
                      disabled={busy}
                      onClick={() => {
                        setArmedId(null);
                        onReconnectHost(h.id);
                      }}
                    >
                      重连
                    </button>
                  )}
                  <button
                    type="button"
                    className={`ghost small danger${isArmed ? " armed" : ""}`}
                    data-action="forget"
                    disabled={busy}
                    onClick={() => {
                      if (isArmed) {
                        setArmedId(null);
                        onForgetHost(h.id);
                      } else {
                        setArmedId(h.id);
                      }
                    }}
                  >
                    {isArmed ? "再点一次移除" : "移除"}
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

      {actionError && <ErrorBox error={actionError} />}
      {pairingPanel}
    </section>
  );
}
