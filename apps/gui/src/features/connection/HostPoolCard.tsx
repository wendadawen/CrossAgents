import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { ErrorBox } from "../../components";
import type { HostSummary } from "../../hostTypes";
import { OsIcon } from "../../osIcon";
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
  onRenameHost: (hostId: string, alias: string) => Promise<void>;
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
  onRenameHost,
  onReconnectHost,
  onForgetHost,
  pairingPanel,
}: HostPoolCardProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");
  const [savingRename, setSavingRename] = useState(false);
  const [armedId, setArmedId] = useState<string | null>(null);

  useEffect(() => {
    if (!armedId) return;
    const timer = setTimeout(() => setArmedId(null), 3500);
    return () => clearTimeout(timer);
  }, [armedId]);

  useEffect(() => {
    if (editingId && !hosts.some((h) => h.id === editingId)) {
      setEditingId(null);
    }
  }, [editingId, hosts]);

  async function submitRename(e: FormEvent, host: HostSummary) {
    e.preventDefault();
    if (savingRename || busy) return;
    const trimmed = draftName.trim();
    if (!host.alias?.trim() && trimmed === host.name) {
      setEditingId(null);
      return;
    }
    setSavingRename(true);
    try {
      await onRenameHost(host.id, trimmed);
      setEditingId(null);
    } catch {
      // Action error is surfaced via actionError prop.
    } finally {
      setSavingRename(false);
    }
  }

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
            <span className="setting-hint">尚未配对任何主机</span>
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
                {editingId === h.id ? (
                  <form className={styles.renameForm} onSubmit={(e) => void submitRename(e, h)}>
                    <input
                      className={styles.renameInput}
                      value={draftName}
                      onChange={(e) => setDraftName(e.target.value)}
                      placeholder={h.rawHost || "主机名称（留空恢复默认）"}
                      maxLength={64}
                      disabled={busy || savingRename}
                      aria-label="主机名称"
                      autoFocus
                    />
                    <button type="submit" className="primary small" disabled={busy || savingRename}>
                      {savingRename ? "保存中…" : "保存"}
                    </button>
                    <button
                      type="button"
                      className="ghost small"
                      disabled={savingRename}
                      onClick={() => setEditingId(null)}
                    >
                      取消
                    </button>
                  </form>
                ) : (
                  <>
                    <div className={styles.hostMain}>
                      <OsIcon os={h.os} size={16} />
                      <div className={styles.hostIdentity}>
                        <div className={styles.hostTitleRow}>
                          <span className={styles.hostName}>{h.name}</span>
                          {isActive && <span className="chip small accent">当前</span>}
                          <span
                            className={`chip small ${badge.toneClass}`}
                            title={h.kind === "remote" && h.rttMs && h.rttMs > 0 ? `RTT ${h.rttMs}ms` : undefined}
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
                      <button
                        type="button"
                        className="ghost small"
                        disabled={busy}
                        onClick={() => {
                          setArmedId(null);
                          setEditingId(h.id);
                          setDraftName(h.alias?.trim() || h.name);
                        }}
                      >
                        改名
                      </button>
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
                      {h.kind === "remote" && (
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
                      )}
                    </div>
                  </>
                )}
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
