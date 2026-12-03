import "./fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/frame.css";
import "./styles/menus.css";
import "./styles/session.css";
import "./styles/pages.css";
import "./styles/prose.css";
import "./styles/v3.css";
import { StrictMode, useEffect, useState, type ComponentType } from "react";
import { createRoot } from "react-dom/client";
import { installProseRuntime } from "./app/proseRuntime";
import { App } from "./App";
import { startActivity } from "./state/activity";
import type { RemoteClientBridge, RemoteClientSnapshot, RemotePairingRecord } from "./bridge";
import { startEventLog } from "./state/eventlog";
import { startEvents } from "./state/hub";
import { startTheme } from "./lib/theme";
import { startPhoneViewport } from "./platform/viewport";
import { installTauriBridge } from "./tauriBridge";

installProseRuntime();
startPhoneViewport();

function RemoteAppShell({
  client,
  PairingGate,
}: {
  client: RemoteClientBridge;
  PairingGate: ComponentType<{
    onPaired: (record: RemotePairingRecord) => void | Promise<void>;
    revokedNotice?: string;
    onDismissRevokedNotice?: () => void;
  }>;
}) {
  const [snap, setSnap] = useState<RemoteClientSnapshot>(() => client.getSnapshot());
  const [booted, setBooted] = useState(false);

  useEffect(() => client.onSnapshot(setSnap), [client]);

  const paired = snap.phase !== "unpaired" && snap.pairing !== null;
  useEffect(() => {
    if (!paired || booted) return;
    setBooted(true);
    startEvents();
    startActivity();
    startEventLog();
  }, [paired, booted]);

  if (!paired) {
    return (
      <PairingGate
        onPaired={(record) => client.pairWithRecord(record)}
        revokedNotice={snap.revokedNotice}
        onDismissRevokedNotice={() => client.dismissRevokedNotice()}
      />
    );
  }
  if (!booted) return null;
  return <App />;
}

const target: "desktop" | "android" | "web" =
  typeof __TARGET__ === "undefined" ? "desktop" : __TARGET__;

if (target !== "desktop") {
  const [{ installRemoteBridge }, { PairingGate }] = await Promise.all([
    import("./remote/remoteBridge"),
    import("./remote/PairingGate"),
  ]);
  const bridge = installRemoteBridge(target);
  const client = bridge.remoteClient!;
  startTheme();
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <RemoteAppShell client={client} PairingGate={PairingGate} />
    </StrictMode>,
  );
} else {
  // `npm run preview:mock`: answer from made-up data before anything talks to the hub. The
  // branch (and the dynamic import with it) is dropped from other builds.
  let start = true;
  if (__MOCK__) {
    const mock = await import("./dev/mock");
    start = mock.install();
  }

  if (start) {
    installTauriBridge();
    startTheme();
    startEvents();
    startActivity();
    startEventLog();

    createRoot(document.getElementById("root")!).render(
      <StrictMode>
        <App />
      </StrictMode>,
    );
  }
}
