// Page-level container for sharing the currently active Hub (local or remote) via iroh link & invite codes.

import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import { ApiError, api, errorText } from "../../api";
import { useFeatureSupport } from "../../lib/features";
import { useHosts } from "../../lib/useHosts";
import { useHubInfo } from "../../state/hub";
import { HostGuideView } from "./HostGuide";
import { hostActionErrorText } from "./model";

export type HostGuideProps = {
  /** Optional display name override for the currently active host. */
  hostName?: string;
};

/** Self-contained sharing & invite guide for the currently connected Hub (embedded in Settings -> Device). */
export function HostGuide({ hostName }: HostGuideProps = {}) {
  const { activeHost, activeHostId } = useHosts();
  const hub = useHubInfo();
  const linkSupport = useFeatureSupport("link");
  const [status, setStatus] = useState<LinkStatus>();
  const [invite, setInvite] = useState<LinkInvite>();
  const [inviteLevel, setInviteLevel] = useState<DeviceLevel>("write");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [relay, setRelay] = useState("");
  const [advanced, setAdvanced] = useState(false);
  const [details, setDetails] = useState(false);
  const relayTouched = useRef(false);

  const canLoad = (!linkSupport.known || linkSupport.show) && (!activeHost || activeHost.status === "connected");

  const loadLinkStatus = useCallback(
    () =>
      api.linkStatus().then(
        (s) => {
          setStatus(s);
          setError(undefined);
          if (!relayTouched.current) setRelay(s.custom_relay ?? "");
          if (s.custom_relay) {
            setAdvanced(true);
            setDetails(true);
          }
        },
        (e) => setError(errorText(e)),
      ),
    [],
  );

  useEffect(() => {
    relayTouched.current = false;
    setStatus(undefined);
    setInvite(undefined);
    setError(undefined);
    setRelay("");
    setAdvanced(false);
    setDetails(false);
  }, [activeHostId]);

  useEffect(() => {
    if (!canLoad) return;
    void loadLinkStatus();
  }, [canLoad, activeHostId, loadLinkStatus]);

  useEffect(() => {
    if (!canLoad || status?.state !== "starting") return;
    const timer = setInterval(() => void loadLinkStatus(), 2000);
    return () => clearInterval(timer);
  }, [canLoad, status?.state, loadLinkStatus]);

  async function runAction<T>(work: () => Promise<T>, then: (value: T) => void) {
    setBusy(true);
    setError(undefined);
    try {
      then(await work());
    } catch (err) {
      setError(hostActionErrorText(errorText(err), err instanceof ApiError && err.status === 403));
    } finally {
      setBusy(false);
    }
  }

  const targetName = hostName?.trim() || activeHost?.name || hub.data?.machine?.hostname;
  const heading = targetName ? `共享 Hub（${targetName}）` : "共享 Hub";

  return (
    <HostGuideView
      heading={heading}
      linkSupported={{ known: linkSupport.known, show: linkSupport.show }}
      status={status}
      invite={invite}
      inviteLevel={inviteLevel}
      onInviteLevelChange={setInviteLevel}
      error={error}
      busy={busy}
      relay={relay}
      onRelayChange={(value) => {
        relayTouched.current = true;
        setRelay(value);
      }}
      advanced={advanced}
      onAdvancedChange={setAdvanced}
      details={details}
      onDetailsChange={setDetails}
      onTurnOn={() =>
        void runAction(() => api.setLink({ enabled: true, relay: relay.trim() || undefined }), setStatus)
      }
      onTurnOff={() =>
        void runAction(
          () => api.setLink({ enabled: false }),
          (s) => {
            setStatus(s);
            setInvite(undefined);
          },
        )
      }
      onCreateInvite={() =>
        void runAction(
          () => api.createLinkInvite(inviteLevel),
          (made) => {
            setInvite(made);
            void loadLinkStatus();
          },
        )
      }
    />
  );
}
