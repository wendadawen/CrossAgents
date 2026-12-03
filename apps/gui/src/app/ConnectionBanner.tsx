import { useState } from "react";
import { dismissRevokedNotice, forgetPairing, reconnectNow } from "../lib/connectionActions";
import { useConnectionState } from "../lib/useConnection";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { Banner } from "../ui/Banner";
import { Button } from "../ui/Button";

export function ConnectionBanner() {
  const conn = useConnectionState();
  const snap = useRemoteSnapshot();
  const [closed, setClosed] = useState<string>();

  const revokedNotice = snap?.revokedNotice?.trim() || conn?.revokedNotice?.trim();
  const snapRevoked = snap?.phase === "revoked";
  const forgetActive = () => forgetPairing(snap?.activeHostId || conn?.activeHostId);
  const noticeBanner = revokedNotice ? (
    <Banner
      tone="error"
      actions={
        snapRevoked ? (
          <Button size="sm" variant="ghost" onClick={forgetActive}>
            重新配对
          </Button>
        ) : undefined
      }
      onClose={() => void dismissRevokedNotice()}
    >
      {revokedNotice}
    </Banner>
  ) : null;

  let statusBanner = null;
  if (snap && snap.phase !== "connected" && snap.phase !== "unpaired" && snap.phase !== "connecting") {
    const key = `${snap.phase}:${snap.detail}`;
    if (closed !== key) {
      if (snapRevoked && !noticeBanner) {
        statusBanner = (
          <Banner
            tone="error"
            actions={
              <Button size="sm" variant="ghost" onClick={forgetActive}>
                重新配对
              </Button>
            }
          >
            {snap.detail || "客户端授权已被 Hub 吊销"}
          </Banner>
        );
      } else if (snap.phase === "offline") {
        statusBanner = (
          <Banner
            tone="error"
            actions={
              <Button size="sm" variant="ghost" onClick={reconnectNow}>
                重连
              </Button>
            }
            onClose={() => setClosed(key)}
          >
            {snap.detail || "与 Hub 连接中断"}
          </Banner>
        );
      }
    }
  }

  if (!noticeBanner && !statusBanner) return null;
  return (
    <>
      {noticeBanner}
      {statusBanner}
    </>
  );
}
