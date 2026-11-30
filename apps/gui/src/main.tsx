import { StrictMode, useEffect, useState, type ComponentType } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { startActivity } from "./activity";
import type { RemoteClientBridge, RemoteClientSnapshot, RemotePairingRecord } from "./bridge";
import { startEventLog } from "./eventlog";
import { startExtensionsUi } from "./extensions/wire";
import { startEvents } from "./hub";
import { startChatProfileSync } from "./lib/chatProfile";
import { startTheme } from "./lib/theme";
import { startPhoneViewport } from "./platform/viewport";
import { installTauriBridge } from "./tauriBridge";
import "./fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/frame.css";
import "./styles.css";
import "./shell/shell.css";
import "./mobile.css";
// Last: the phone layer overrides the desktop and narrow rules above it (docs/design/v4 §6.0.1).
import "./phone.css";

startPhoneViewport();

function RemoteAppShell({
  client,
  PairingGate,
}: {
  client: RemoteClientBridge;
  PairingGate: ComponentType<{ onPaired: (record: RemotePairingRecord) => void | Promise<void> }>;
}) {
  const [snap, setSnap] = useState<RemoteClientSnapshot>(() => client.getSnapshot());
  const [booted, setBooted] = useState(false);

  useEffect(() => client.onSnapshot(setSnap), [client]);

  const paired = snap.phase !== "unpaired" && snap.pairing !== null;
  useEffect(() => {
    if (!paired || booted) return;
    setBooted(true);
    startEvents();
    startChatProfileSync();
    startActivity();
    startEventLog();
  }, [paired, booted]);

  if (!paired) {
    return <PairingGate onPaired={(record) => client.pairWithRecord(record)} />;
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
    startChatProfileSync();
    startActivity();
    startEventLog();
    // Extensions load beside the app: a failure marks that one failed, the page keeps running.
    startExtensionsUi();

    createRoot(document.getElementById("root")!).render(
      <StrictMode>
        <App />
      </StrictMode>,
    );
  }
}
