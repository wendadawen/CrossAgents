import type { RemotePhase } from "../bridge";

const KEEP_ALIVE_PREF_KEY = "crossagents.android.keepAlive";

type NativeKeepAliveBridge = {
  isSupported(): boolean;
  isRunning(): boolean;
  start(title: string, text: string): boolean;
  update(title: string, text: string): void;
  stop(): void;
  isIgnoringBatteryOptimizations(): boolean;
  requestIgnoreBatteryOptimizations(): boolean;
};

function getNativeKeepAlive(): NativeKeepAliveBridge | undefined {
  if (typeof window === "undefined") return undefined;
  return (window as Window & { CrossAgentsAndroidKeepAlive?: NativeKeepAliveBridge })
    .CrossAgentsAndroidKeepAlive;
}

export function isKeepAliveEnabled(): boolean {
  if (typeof localStorage === "undefined") return true;
  try {
    return localStorage.getItem(KEEP_ALIVE_PREF_KEY) !== "0";
  } catch {
    return true;
  }
}

export function setKeepAlivePreference(enabled: boolean): void {
  if (typeof localStorage === "undefined") return;
  try {
    localStorage.setItem(KEEP_ALIVE_PREF_KEY, enabled ? "1" : "0");
  } catch {
    // ignore storage failures
  }
}

export function getAndroidKeepAliveConfig(): {
  supported: boolean;
  enabled: boolean;
  running: boolean;
  ignoringBatteryOptimizations: boolean;
} {
  const native = getNativeKeepAlive();
  const enabled = isKeepAliveEnabled();
  if (!native?.isSupported?.()) {
    return {
      supported: false,
      enabled,
      running: false,
      ignoringBatteryOptimizations: true,
    };
  }
  return {
    supported: true,
    enabled,
    running: Boolean(native.isRunning?.()),
    ignoringBatteryOptimizations: Boolean(native.isIgnoringBatteryOptimizations?.()),
  };
}

export function syncAndroidKeepAlive(opts: {
  paired: boolean;
  phase: RemotePhase;
  host?: string;
  allowColdStart: boolean;
}): void {
  const native = getNativeKeepAlive();
  if (!native?.isSupported?.()) return;

  if (!opts.paired || !isKeepAliveEnabled() || opts.phase === "revoked") {
    native.stop();
    return;
  }

  const title = "CrossAgents";
  let text = "已保持后台连接";
  if (opts.phase === "connected") {
    text = opts.host ? `已连接 ${opts.host}` : "已保持后台连接";
  } else if (opts.phase === "connecting") {
    text = opts.host ? `正在连接 ${opts.host}…` : "正在连接中心…";
  } else if (opts.phase === "offline") {
    text = "连接已断开，等待自动重连";
  }

  if (native.isRunning()) {
    native.update(title, text);
    return;
  }

  const visible = typeof document === "undefined" || document.visibilityState !== "hidden";
  if (opts.allowColdStart && visible) {
    native.start(title, text);
  }
}

export function requestAndroidIgnoreBatteryOptimizations(): boolean {
  const native = getNativeKeepAlive();
  if (!native?.isSupported?.()) return false;
  return Boolean(native.requestIgnoreBatteryOptimizations());
}
