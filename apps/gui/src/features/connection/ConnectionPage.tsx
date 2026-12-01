// 设置 → 连接 (docs/ARCHITECTURE.md): which hub this window talks to, and guided ways
// to join two machines: this one is the centre (turn on the built-in hole punching and hand out
// a one-time pairing code), or this one joins a centre (paste the code). The
// token never reaches this page: pairing runs in the main process (`bridge.connection`), and a
// switch reloads the window.

import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import { ApiError, api, errorText } from "../../api";
import type { ConnectionState, CrossAgentsBridge, RemoteClientBridge } from "../../bridge";
import { InfoTip } from "../../components";
import { useHubInfo } from "../../hub";
import { useFeatureSupport } from "../../lib/features";
import { useConnectionState } from "../../lib/useConnection";
import { useRemoteSnapshot } from "../../lib/useRemoteSnapshot";
import { useArmed } from "../../parts";
import { usePlatform } from "../../platform";
import { HostGuide } from "./HostGuide";
import { hostActionErrorText, inferDefaultGoal, resolveEffectiveState, type Goal } from "./model";
import { PairedCenterCard } from "./PairedCenterCard";
import { PairingPanel } from "./PairingPanel";
import { CurrentConnectionCard, RemoteTunnelDiagnostics } from "./TunnelStatus";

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
          浏览器仅支持连接当前中心；配对远程中心请使用桌面端或手机 App。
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
  const hubInfo = useHubInfo();
  const remoteSnapshot = useRemoteSnapshot();
  const linkSupport = useFeatureSupport("link");
  const liveHost = state.mode === "remote" ? hubInfo.data?.machine?.hostname?.trim() : undefined;
  const effectiveState = resolveEffectiveState(state, liveHost);
  const paired = effectiveState.remote;

  const [goal, setGoal] = useState<Goal>(() =>
    inferDefaultGoal({
      isPairingClient,
      mode: state.mode,
      bundledHub: state.bundledHub,
      hasPairedRemote: !!paired,
    }),
  );
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const forget = useArmed();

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

  const canLoadHostLink =
    !isPairingClient &&
    goal === "host" &&
    effectiveState.mode === "local" &&
    !!effectiveState.bundledHub &&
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

  return (
    <>
      <CurrentConnectionCard state={effectiveState} />

      {!isPairingClient && (
        <section className="settings-section" data-section="guide">
          <div className="settings-head">
            <h2>要做什么</h2>
          </div>
          <div className="guide-goals" role="tablist" aria-label="要做什么">
            <button type="button" role="tab" aria-selected={goal === "join"} className={goal === "join" ? "active" : ""} data-action="goal-join" onClick={() => setGoal("join")}>
              <span className="guide-goal-title">
                连接主机
                <InfoTip focusable={false} text="连到另一台中心，并自动接入本机 CLI" />
              </span>
            </button>
            <button type="button" role="tab" aria-selected={goal === "host"} className={goal === "host" ? "active" : ""} data-action="goal-host" onClick={() => setGoal("host")}>
              <span className="guide-goal-title">
                共享本机
                <InfoTip focusable={false} text="将本机设为中心，生成配对码供其他设备连接" />
              </span>
            </button>
          </div>
        </section>
      )}

      {isPairingClient || goal === "join" ? (
        <PairingPanel
          state={effectiveState}
          canScanQr={isPairingClient}
          onPairCode={async (code, name) => {
            try {
              await bridge.pairCode(code, name);
            } catch (err) {
              throw new Error(errorText(err));
            }
          }}
          onSubscribePairStep={(listener) => bridge.onPairStep(listener)}
        />
      ) : (
        <HostGuide
          state={effectiveState}
          linkSupported={{ known: linkSupport.known, show: linkSupport.show }}
          status={linkStatus}
          invite={invite}
          inviteLevel={inviteLevel}
          onInviteLevelChange={setInviteLevel}
          error={hostError}
          busy={hostBusy}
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

      {paired && (
        <PairedCenterCard
          state={effectiveState}
          paired={paired}
          isPairingClient={isPairingClient}
          hasShareNodeToggle={!!bridge.setShareNode}
          busy={busy}
          forgetArmed={forget.armed}
          actionError={actionError}
          onUseLocal={() => void act(() => bridge.use("local"))}
          onUseRemote={() => void act(() => bridge.use("remote"))}
          onReconnect={() => void act(() => bridge.reconnect())}
          onToggleShareNode={(enabled) => void act(() => bridge.setShareNode!(enabled))}
          onForgetClick={() => forget.click(() => void act(() => bridge.forget()))}
        />
      )}

      {isPairingClient && client && <RemoteTunnelDiagnostics client={client} snapshot={remoteSnapshot} />}
    </>
  );
}
