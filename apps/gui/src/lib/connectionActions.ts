// The two things a connection banner can do. Kept here so app/ never touches the bridge itself.

export function reconnectNow(): void {
  void window.crossagents?.remoteClient?.reconnectNow();
}

export function forgetPairing(): void {
  void window.crossagents?.connection?.forget();
}

export function dismissRevokedNotice(): void {
  void window.crossagents?.connection?.dismissRevokedNotice?.();
}
