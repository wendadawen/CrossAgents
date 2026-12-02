// The connection banner actions. Kept here so app/ never touches the bridge itself.

import { getConnectionBridge, getRemoteClient } from "../platform/bridge.ts";

export function reconnectNow(): void {
  void getRemoteClient()?.reconnectNow();
}

export function forgetPairing(hostId?: string): void {
  const conn = getConnectionBridge();
  if (!conn) return;
  if (hostId) {
    void conn.forgetHost(hostId);
    return;
  }
  void conn.get().then((state) => {
    if (state.activeHostId) {
      return conn.forgetHost(state.activeHostId);
    }
  }).catch(() => {});
}

export function dismissRevokedNotice(): void {
  void getConnectionBridge()?.dismissRevokedNotice();
}
