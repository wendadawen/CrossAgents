// 设置 → 主机与连接: Multi-Hub host pool management, inline pairing, and desktop host sharing.

import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import { ApiError, api, errorText } from "../../api";
import type { ConnectionState, CrossAgentsBridge, RemoteClientBridge } from "../../bridge";
import { useFeatureSupport } from "../../lib/features";
import { useConnectionState } from "../../lib/useConnection";
import { useHosts } from "../../lib/useHosts";
import { useRemoteSnapshot } from "../../lib/useRemoteSnapshot";
import { usePlatform } from "../../platform";
import { HostGuide } from "./HostGuide";
import { HostPoolCard } from "./HostPoolCard";
import { hostActionErrorText } from "./model";
import { PairingPanel } from "./PairingPanel";
import { RemoteTunnelDiagnostics } from "./TunnelStatus";

type Bridge = NonNullable<CrossAgentsBridge["connection"]>;

export type ConnectionPageProps = {
  client?: RemoteClientBridge;
};

export function ConnectionPage({ client }: ConnectionPageProps) {
  const bridge = window.crossagents?.connection;
  const state = useConnectionState();
  // A plain browser tab has no main process: no token storage, so no remote hub.
  if (!bridge) {
    return (
      <section className="settings-section">
        <p className="settings-lead">
          浏览器仅支持连接当前主机；配对远程主机请使用桌面端或手机 App。
        </p>
      </section>
    );
  }
  if (!state) return <p className="settings-lead">正在读取连接状态…</p>;
  return <ConnectionContent bridge={bridge} state={state} client={client} />;
}

function ConnectionContent({
  bridge,
  state,
  client,
}: {
  bridge: Bridge;
  state: ConnectionState;
  client?: RemoteClientBridge;
}) {
  const { can } = usePlatform();
  const isPairingClient = can.pairing;
  const { hosts, activeHostId, switchHost, renameHost, reconnectHost, forgetHost } = useHosts();
  const remoteSnapshot = useRemoteSnapshot();
  const linkSupport = useFeatureSupport("link");

  const [pairingOpen, setPairingOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();

  // Host guide state & hub link API calls (kept in *Page.tsx).
  const [linkStatus, setLinkStatus] = useState<LinkStatus>();
  const [invite, setInvite] = useState<LinkInvite>();
  const [inviteLevel, setInviteLevel] = useState<DeviceLevel>("write");
  const [hostError, setHostError] = useState<string>();
  const [hostBusy, setHostBusy] = useState(false);
  const [relay, setRelay] = useState("");
  const [advanced, setAdvanced] = useState(false);
  const [details, setDetails] = useState(false);
  const relayTouched = useRef(false);

  const activeStateHost = state.hosts.find((h) => h.id === state.activeHostId);
  const canLoadHostLink =
    !isPairingClient &&
    activeStateHost?.kind !== "remote" &&
    !!state.bundledHub &&
    (!linkSupport.known || linkSupport.show);

  const loadLinkStatus = useCallback(
    () =>
      api.linkStatus().then(
        (s) => {
          setLinkStatus(s);
          if (!relayTouched.current) setRelay(s.custom_relay ?? "");
          if (s.custom_relay) {
            setAdvanced(true);
            setDetails(true);
          }
        },
        (e) => setHostError(errorText(e)),
      ),
    [],
  );

  useEffect(() => {
    if (!canLoadHostLink) return;
    void loadLinkStatus();
  }, [canLoadHostLink, loadLinkStatus]);

  useEffect(() => {
    if (!canLoadHostLink || linkStatus?.state !== "starting") return;
    const timer = setInterval(() => void loadLinkStatus(), 2000);
    return () => clearInterval(timer);
  }, [canLoadHostLink, linkStatus?.state, loadLinkStatus]);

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

  async function runHostAction<T>(work: () => Promise<T>, then: (value: T) => void) {
    setHostBusy(true);
    setHostError(undefined);
    try {
      then(await work());
    } catch (err) {
      setHostError(hostActionErrorText(errorText(err), err instanceof ApiError && err.status === 403));
    } finally {
      setHostBusy(false);
    }
  }

  const turnOnLink = () =>
    void runHostAction(() => api.setLink({ enabled: true, relay: relay.trim() || undefined }), setLinkStatus);

  const turnOffLink = () =>
    void runHostAction(
      () => api.setLink({ enabled: false }),
      (s) => {
        setLinkStatus(s);
        setInvite(undefined);
      },
    );

  const createInvite = () =>
    void runHostAction(
      () => api.createLinkInvite(inviteLevel),
      (made) => {
        setInvite(made);
        void loadLinkStatus();
      },
    );

  const showPairing = pairingOpen || hosts.length === 0;

  return (
    <>
      <HostPoolCard
        hosts={hosts}
        activeHostId={activeHostId}
        busy={busy}
        actionError={actionError}
        pairingOpen={showPairing}
        canTogglePairing={hosts.length > 0}
        onTogglePairing={() => setPairingOpen((open) => !open)}
        onSwitchHost={(hostId) => void act(() => switchHost(hostId, "#/settings/connection")).catch(() => {})}
        onRenameHost={(hostId, alias) => act(() => renameHost(hostId, alias))}
        onReconnectHost={(hostId) => void act(() => reconnectHost(hostId)).catch(() => {})}
        onForgetHost={(hostId) => void act(() => forgetHost(hostId)).catch(() => {})}
        pairingPanel={
          showPairing ? (
            <PairingPanel
              state={state}
              canScanQr={isPairingClient}
              onCancel={hosts.length > 0 ? () => setPairingOpen(false) : undefined}
              onPairCode={async (code, name) => {
                try {
                  await bridge.pairCode(code, name);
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

      {!isPairingClient && state.bundledHub && (
        <HostGuide
          state={state}
          linkSupported={{ known: linkSupport.known, show: linkSupport.show }}
          status={linkStatus}
          invite={invite}
          inviteLevel={inviteLevel}
          onInviteLevelChange={setInviteLevel}
          error={hostError}
          busy={hostBusy}
          switchBusy={busy}
          onSwitchLocal={() => void act(() => switchHost("local", "#/settings/connection")).catch(() => {})}
          relay={relay}
          onRelayChange={(value) => {
            relayTouched.current = true;
            setRelay(value);
          }}
          advanced={advanced}
          onAdvancedChange={setAdvanced}
          details={details}
          onDetailsChange={setDetails}
          onTurnOn={turnOnLink}
          onTurnOff={turnOffLink}
          onCreateInvite={createInvite}
        />
      )}

      {isPairingClient && client && <RemoteTunnelDiagnostics client={client} snapshot={remoteSnapshot} />}
    </>
  );
}
