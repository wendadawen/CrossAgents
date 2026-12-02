// The connection banner actions. Kept here so app/ never touches the bridge itself.

export function reconnectNow(): void {
  void window.crossagents?.remoteClient?.reconnectNow();
}

export function forgetPairing(hostId?: string): void {
  const conn = window.crossagents?.connection;
  if (!conn) return;
  if (hostId) {
    void conn.forgetHost(hostId);
    return;
  }
  void conn.get().then((state) => {
    if (state.activeHostId && state.activeHostId !== "local") {
      return conn.forgetHost(state.activeHostId);
    }
  }).catch(() => {});
}

export function dismissRevokedNotice(): void {
  void window.crossagents?.connection?.dismissRevokedNotice();
}
