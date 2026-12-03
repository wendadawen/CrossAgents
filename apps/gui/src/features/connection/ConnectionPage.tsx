// 设置 → 我的连接: Client identity, uniform Multi-Hub host pool, desktop local Hub switch, and mobile diagnostics.

import { useCallback, useEffect, useState, type FormEvent } from "react";
import { errorText } from "../../api";
import type { ConnectionState, CrossAgentsBridge, LocalHubStatus, LocalHubSwitch, RemoteClientBridge } from "../../bridge";
import { useConnectionState } from "../../lib/useConnection";
import { useHosts } from "../../lib/useHosts";
import { useRemoteSnapshot } from "../../lib/useRemoteSnapshot";
import { usePlatform } from "../../platform";
import { getConnectionBridge, getLocalHubBridge } from "../../platform/bridge";
import { ErrorBox, InfoTip, SettingLabel } from "../../ui";
import styles from "./Connection.module.css";
import { HostPoolCard } from "./HostPoolCard";
import { PairingPanel } from "./PairingPanel";
import { RemoteTunnelDiagnostics } from "./TunnelStatus";

type Bridge = NonNullable<CrossAgentsBridge["connection"]>;

export type ConnectionPageProps = {
  client?: RemoteClientBridge;
};

export function ConnectionPage({ client }: ConnectionPageProps) {
  const bridge = getConnectionBridge();
  const state = useConnectionState();
  if (!bridge) {
    return (
      <section className="settings-section">
        <p className="settings-lead">
          浏览器只连接当前 Hub。要连接更多 Hub，请用桌面端或手机 App。
        </p>
      </section>
    );
  }
  if (!state) return <p className="settings-lead">正在读取连接状态…</p>;
  return <ConnectionContent bridge={bridge} state={state} client={client} localHub={getLocalHubBridge()} />;
}

function ClientIdentityCard({
  clientName,
  onSave,
}: {
  clientName: string;
  onSave: (name: string) => Promise<void>;
}) {
  const [draft, setDraft] = useState(clientName);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string>();

  useEffect(() => {
    setDraft(clientName);
  }, [clientName]);

  const trimmed = draft.trim();
  const dirty = trimmed !== clientName.trim();

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !dirty) return;
    setBusy(true);
    setError(undefined);
    setSaved(false);
    try {
      await onSave(trimmed);
      setSaved(true);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-section" data-section="client-identity">
      <div className="settings-head">
        <h2>客户端名称</h2>
      </div>
      <div className="setting-card">
        <div className="setting-line">
          <SettingLabel
            label="当前客户端名称"
            hint="已连接的各个 Hub 都会在客户端列表里显示这个名称，修改后自动同步。"
          />
          <form className={styles.clientNameForm} onSubmit={(e) => void submit(e)}>
            <input
              className={styles.renameInput}
              value={draft}
              onChange={(e) => {
                setDraft(e.target.value);
                setSaved(false);
                setError(undefined);
              }}
              maxLength={64}
              disabled={busy}
              aria-label="客户端名称"
            />
            <button type="submit" className="primary small" disabled={busy || !dirty || !trimmed}>
              {busy ? "保存中…" : "保存"}
            </button>
            {saved && !dirty && <span className="chip small ok">已同步</span>}
          </form>
        </div>
      </div>
      {error && <ErrorBox error={error} />}
    </section>
  );
}

function LocalHubCard({
  localHub,
  connectedHubIds,
  activeHostId,
  hosts,
  onSwitchHost,
}: {
  localHub: LocalHubSwitch;
  connectedHubIds: ReadonlySet<string>;
  activeHostId: string;
  hosts: readonly { id: string; hubId?: string; status: string }[];
  onSwitchHost: (hostId: string) => void;
}) {
  const [status, setStatus] = useState<LocalHubStatus>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  const refresh = useCallback(async () => {
    try {
      setStatus(await localHub.status());
    } catch (err) {
      setError(errorText(err));
    }
  }, [localHub]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function run(work: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await work();
      await refresh();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const matched = status?.hubId ? hosts.find((h) => h.hubId === status.hubId) : undefined;
  const alreadyActive = Boolean(matched && matched.id === activeHostId && matched.status === "connected");
  const alreadyEnrolled = Boolean(status?.hubId && connectedHubIds.has(status.hubId));

  const badge = !status
    ? { label: "检测中…", cls: "" }
    : status.running
      ? { label: "运行中", cls: "ok" }
      : status.installed
        ? { label: "未运行", cls: "" }
        : { label: "未安装", cls: "warn" };

  const localHubTip = status && !status.installed
    ? "未检测到本机 crossagents 程序，可通过完整安装包或命令行安装"
    : "独立后台服务，可按需启停并以客户端身份连接";
  const liveMeta = status?.running ? [status.hostname, status.url].filter(Boolean).join(" · ") : undefined;

  return (
    <section className="settings-section" data-section="local-hub">
      <div className="settings-head">
        <h2>本机 Hub 服务</h2>
      </div>
      <div className="setting-card">
        <div className="setting-line">
          <div className={styles.hostIdentity}>
            <div className={styles.hostTitleRow}>
              <span className={styles.hostName}>本机后台服务</span>
              <InfoTip text={localHubTip} />
              <span className={`chip small ${badge.cls}`}>{badge.label}</span>
              {status?.updateAvailable && (
                <span className="chip small warn" title={`当前运行 v${status.runningVersion ?? "?"}，可升级至 v${status.bundledVersion ?? "?"}`}>
                  有新版本
                </span>
              )}
              {alreadyActive && <span className="chip small accent">当前已连接</span>}
            </div>
            {liveMeta && <div className="setting-hint">{liveMeta}</div>}
          </div>

          <div className={styles.hostActions}>
            {status?.running ? (
              <>
                {status.updateAvailable && (
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy}
                    onClick={() => void run(() => localHub.restart())}
                  >
                    重启升级
                  </button>
                )}
                {matched && !alreadyActive ? (
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy}
                    onClick={() => onSwitchHost(matched.id)}
                  >
                    切换到本机
                  </button>
                ) : !alreadyEnrolled ? (
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy}
                    onClick={() => void run(() => localHub.connect())}
                  >
                    一键连接本机
                  </button>
                ) : null}
                <button
                  type="button"
                  className="ghost small"
                  disabled={busy}
                  onClick={() => void run(() => localHub.stop())}
                >
                  停止
                </button>
              </>
            ) : (
              status?.installed && (
                <>
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy}
                    onClick={() => void run(() => localHub.connect())}
                  >
                    启动并连接本机
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busy}
                    onClick={() => void run(() => localHub.start())}
                  >
                    仅启动
                  </button>
                </>
              )
            )}
          </div>
        </div>
      </div>
      {error && <ErrorBox error={error} />}
    </section>
  );
}

function ConnectionContent({
  bridge,
  state,
  client,
  localHub,
}: {
  bridge: Bridge;
  state: ConnectionState;
  client?: RemoteClientBridge;
  localHub?: LocalHubSwitch;
}) {
  const { can } = usePlatform();
  const isPairingClient = can.pairing;
  const { hosts, activeHostId, clientName, setClientName, switchHost, reconnectHost, forgetHost } = useHosts();
  const remoteSnapshot = useRemoteSnapshot();

  const [pairingOpen, setPairingOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();

  async function act(run: () => Promise<unknown>) {
    setBusy(true);
    setActionError(undefined);
    try {
      await run();
    } catch (err) {
      setActionError(errorText(err));
      throw err;
    } finally {
      setBusy(false);
    }
  }

  const showPairing = pairingOpen || hosts.length === 0;
  const connectedHubIds = new Set(hosts.map((h) => h.hubId).filter((id): id is string => Boolean(id)));

  return (
    <>
      <ClientIdentityCard clientName={clientName || state.clientName} onSave={setClientName} />

      <HostPoolCard
        hosts={hosts}
        activeHostId={activeHostId}
        busy={busy}
        actionError={actionError}
        pairingOpen={showPairing}
        canTogglePairing={hosts.length > 0}
        onTogglePairing={() => setPairingOpen((open) => !open)}
        onSwitchHost={(hostId) => void act(() => switchHost(hostId, "#/settings/hosts")).catch(() => {})}
        onReconnectHost={(hostId) => void act(() => reconnectHost(hostId)).catch(() => {})}
        onForgetHost={(hostId) => void act(() => forgetHost(hostId)).catch(() => {})}
        pairingPanel={
          showPairing ? (
            <PairingPanel
              canScanQr={isPairingClient}
              onCancel={hosts.length > 0 ? () => setPairingOpen(false) : undefined}
              onPairCode={async (code) => {
                try {
                  await bridge.pairCode(code);
                  setPairingOpen(false);
                } catch (err) {
                  throw new Error(errorText(err));
                }
              }}
              onSubscribePairStep={(listener) => bridge.onPairStep(listener)}
            />
          ) : undefined
        }
      />

      {localHub && (
        <LocalHubCard
          localHub={localHub}
          connectedHubIds={connectedHubIds}
          activeHostId={activeHostId}
          hosts={hosts}
          onSwitchHost={(hostId) => void act(() => switchHost(hostId, "#/settings/hosts")).catch(() => {})}
        />
      )}

      {isPairingClient && client && <RemoteTunnelDiagnostics client={client} snapshot={remoteSnapshot} />}
    </>
  );
}
