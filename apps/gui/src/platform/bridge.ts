// Narrow, typed accessors for the optional `window.crossagents` bridge.

import type { BrowserBridge, NativeBrowser } from "../browserBridge";
import type {
  ConnectionState,
  CrossAgentsBridge,
  HubResponse,
  LocalHubSwitch,
  RemoteClientBridge,
  RemoteClientSnapshot,
} from "../bridge";

const bridgeNow = (): CrossAgentsBridge | undefined =>
  typeof window !== "undefined" ? window.crossagents : undefined;

export const getRemoteClient = (): RemoteClientBridge | undefined => bridgeNow()?.remoteClient;

export const getConnectionBridge = (): CrossAgentsBridge["connection"] => bridgeNow()?.connection;

export const getLocalHubBridge = (): LocalHubSwitch | undefined => bridgeNow()?.localHub;

export const getUpdatesBridge = (): CrossAgentsBridge["updates"] => bridgeNow()?.updates;

export const getBrowserBridge = (): BrowserBridge | undefined => bridgeNow()?.browser;

export const getNativeBrowser = (): NativeBrowser | undefined => bridgeNow()?.nativeBrowser;

export function sendBridgeRequest(
  method: string,
  path: string,
  body: string | null,
): Promise<HubResponse> | undefined {
  return bridgeNow()?.request(method, path, body);
}

/** Connects the hub event relay and host-identity listeners when a native/remote bridge is present. */
export function startHubBridgeEvents(
  opts: {
    onSnapshot: (snap: RemoteClientSnapshot) => void;
    onConnection: (conn: ConnectionState) => void;
    onStatus: (status: string) => void;
    onEvent: (raw: string) => void;
  },
  bridge: CrossAgentsBridge | undefined = bridgeNow(),
): boolean {
  if (!bridge) return false;
  if (bridge.remoteClient) {
    let snapUpdates = 0;
    bridge.remoteClient.onSnapshot((snap) => {
      snapUpdates++;
      opts.onSnapshot(snap);
    });
    const snap = bridge.remoteClient.getSnapshot();
    if (snapUpdates === 0) opts.onSnapshot(snap);
  } else if (bridge.connection) {
    let connUpdates = 0;
    bridge.connection.onState((next) => {
      connUpdates++;
      opts.onConnection(next);
    });
    const before = connUpdates;
    void bridge.connection.get().then(
      (next) => {
        if (before === connUpdates) opts.onConnection(next);
      },
      () => {},
    );
  }
  // Subscribe before starting the relay so no event is missed.
  bridge.onStatus(opts.onStatus);
  bridge.onEvent(opts.onEvent);
  bridge.startEvents();
  return true;
}
