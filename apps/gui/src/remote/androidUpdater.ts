import type { CrossAgentsBridge, UpdateState } from "../bridge";
import { BUILTIN_UPDATE_MIRRORS, type UpdateMirrorConfig, type UpdateMirrorMode } from "../lib/updateMirror.ts";

type NativeUpdaterBridge = {
  getStateJson(): string;
  check(): void;
  download(): void;
  install(): void;
  openInstallPermissionSettings?(): void;
  getMirrorConfigJson?(): string;
  setMirrorConfig?(mode: string, customUrl: string): string;
};

type UpdaterWindow = Window & {
  CrossAgentsAndroidUpdater?: NativeUpdaterBridge;
  __crossagentsAndroidUpdateState?: (rawJson: string) => void;
};

const AUTO_CHECK_INITIAL_MS = 2_500;
const AUTO_CHECK_INTERVAL_MS = 4 * 60 * 60 * 1000;
const RESUME_RECHECK_MIN_MS = 30 * 60 * 1000;

function fallbackVersion(): string {
  const build = (globalThis as { __BUILD__?: { version?: string } }).__BUILD__;
  return build?.version?.trim() || "0.0.0";
}

type ParsedSemver = {
  core: [number, number, number];
  pre: string[];
};

function parseSemver(raw: string): ParsedSemver {
  const clean = raw.trim().replace(/^[vV]/, "").split("+")[0] ?? "";
  const dashIdx = clean.indexOf("-");
  const coreStr = dashIdx >= 0 ? clean.slice(0, dashIdx) : clean;
  const preStr = dashIdx >= 0 ? clean.slice(dashIdx + 1) : "";
  const parts = coreStr.split(".");
  return {
    core: [
      Number.parseInt(parts[0] ?? "0", 10) || 0,
      Number.parseInt(parts[1] ?? "0", 10) || 0,
      Number.parseInt(parts[2] ?? "0", 10) || 0,
    ],
    pre: preStr ? preStr.split(".").filter(Boolean) : [],
  };
}

export function compareSemver(remote: string, current: string): number {
  const a = parseSemver(remote);
  const b = parseSemver(current);
  for (let i = 0; i < 3; i++) {
    if (a.core[i] !== b.core[i]) return a.core[i] > b.core[i] ? 1 : -1;
  }
  if (a.pre.length === 0 && b.pre.length === 0) return 0;
  if (a.pre.length === 0) return 1;
  if (b.pre.length === 0) return -1;
  const maxLen = Math.max(a.pre.length, b.pre.length);
  for (let i = 0; i < maxLen; i++) {
    const ai = a.pre[i];
    const bi = b.pre[i];
    if (ai === undefined) return -1;
    if (bi === undefined) return 1;
    if (ai === bi) continue;
    const aNum = /^\d+$/.test(ai);
    const bNum = /^\d+$/.test(bi);
    if (aNum && bNum) return Number(ai) > Number(bi) ? 1 : -1;
    if (aNum) return -1;
    if (bNum) return 1;
    return ai < bi ? -1 : 1;
  }
  return 0;
}

export function formatApkSize(bytes?: number): string {
  if (!bytes || !Number.isFinite(bytes) || bytes <= 0) return "";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  const kb = Math.max(1, Math.round(bytes / 1024));
  return `${kb} KB`;
}

export function parseNativeUpdateState(
  raw: string | null | undefined,
  fallbackCurrent = "0.0.0",
): UpdateState | null {
  if (!raw || !raw.trim()) return null;
  let obj: Record<string, unknown>;
  try {
    obj = JSON.parse(raw) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!obj || typeof obj !== "object") return null;

  const current =
    typeof obj.current === "string" && obj.current.trim() ? obj.current.trim() : fallbackCurrent;
  const nowIso = new Date().toISOString();

  switch (obj.state) {
    case "manual":
      return {
        state: "manual",
        current,
        reason: typeof obj.reason === "string" ? obj.reason : "当前安装版本不支持自动更新。",
      };
    case "idle":
      return { state: "idle", current };
    case "checking":
      return { state: "checking", current };
    case "latest":
      return {
        state: "latest",
        current,
        checked_at: typeof obj.checked_at === "string" ? obj.checked_at : nowIso,
      };
    case "available":
      if (typeof obj.version !== "string" || !obj.version.trim()) return null;
      return {
        state: "available",
        current,
        version: obj.version.trim(),
        size: typeof obj.size === "number" && obj.size > 0 ? obj.size : undefined,
        checked_at: typeof obj.checked_at === "string" ? obj.checked_at : nowIso,
      };
    case "downloading":
      if (typeof obj.version !== "string" || !obj.version.trim()) return null;
      return {
        state: "downloading",
        current,
        version: obj.version.trim(),
        percent:
          typeof obj.percent === "number" && Number.isFinite(obj.percent)
            ? Math.max(0, Math.min(100, Math.round(obj.percent)))
            : 0,
      };
    case "ready":
      if (typeof obj.version !== "string" || !obj.version.trim()) return null;
      return {
        state: "ready",
        current,
        version: obj.version.trim(),
        permission_needed: Boolean(obj.permission_needed),
      };
    case "error":
      return {
        state: "error",
        current,
        message: typeof obj.message === "string" && obj.message ? obj.message : "检查更新失败",
        checked_at: typeof obj.checked_at === "string" ? obj.checked_at : nowIso,
      };
    default:
      return null;
  }
}

export type AndroidUpdatesBridge = NonNullable<CrossAgentsBridge["updates"]> & { destroy(): void };

export function createAndroidUpdatesBridge(): AndroidUpdatesBridge | undefined {
  if (typeof window === "undefined") return undefined;
  const win = window as UpdaterWindow;
  const maybeBridge = win.CrossAgentsAndroidUpdater;
  if (!maybeBridge) return undefined;
  const nativeBridge: NativeUpdaterBridge = maybeBridge;

  const fallbackCurrent = fallbackVersion();
  const listeners = new Set<(state: UpdateState) => void>();
  const pendingCheckWaiters: Array<(state: UpdateState | null) => void> = [];
  let disposed = false;
  let cachedState: UpdateState | null = parseNativeUpdateState(
    nativeBridge.getStateJson(),
    fallbackCurrent,
  ) ?? { state: "idle", current: fallbackCurrent };
  let lastCheckAt = 0;

  function resolveCheckWaiters(state: UpdateState | null) {
    while (pendingCheckWaiters.length > 0) {
      const done = pendingCheckWaiters.shift();
      done?.(state);
    }
  }

  const onNativeUpdateState = (rawJson: string) => {
    if (disposed) return;
    const parsed = parseNativeUpdateState(rawJson, fallbackCurrent);
    if (!parsed) return;
    cachedState = parsed;
    if (parsed.state !== "checking" && parsed.state !== "idle") {
      lastCheckAt = Date.now();
      resolveCheckWaiters(parsed);
    }
    listeners.forEach((cb) => {
      try {
        cb(parsed);
      } catch {
        // ignore listener errors
      }
    });
  };
  win.__crossagentsAndroidUpdateState = onNativeUpdateState;

  function runCheck(): Promise<UpdateState | null> {
    if (disposed) return Promise.resolve(cachedState);
    if (cachedState?.state === "downloading") {
      return Promise.resolve(cachedState);
    }
    lastCheckAt = Date.now();
    return new Promise((resolve) => {
      let timer = 0;
      const onDone = (state: UpdateState | null) => {
        window.clearTimeout(timer);
        resolve(state);
      };
      timer = window.setTimeout(() => {
        const idx = pendingCheckWaiters.indexOf(onDone);
        if (idx >= 0) pendingCheckWaiters.splice(idx, 1);
        resolve(cachedState?.state === "checking" ? null : cachedState);
      }, 65_000);
      pendingCheckWaiters.push(onDone);
      try {
        nativeBridge.check();
      } catch {
        window.clearTimeout(timer);
        const idx = pendingCheckWaiters.indexOf(onDone);
        if (idx >= 0) pendingCheckWaiters.splice(idx, 1);
        resolve(cachedState);
      }
    });
  }

  const initialTimer = window.setTimeout(() => {
    if (disposed) return;
    const fresh = parseNativeUpdateState(nativeBridge.getStateJson(), fallbackCurrent);
    if (fresh) cachedState = fresh;
    if (cachedState?.state === "idle") {
      void runCheck();
    }
  }, AUTO_CHECK_INITIAL_MS);

  const intervalTimer = window.setInterval(() => {
    if (disposed) return;
    if (cachedState?.state !== "downloading" && cachedState?.state !== "checking") {
      void runCheck();
    }
  }, AUTO_CHECK_INTERVAL_MS);

  const onVisibilityChange = () => {
    if (disposed || document.visibilityState !== "visible") return;
    if (
      cachedState?.state === "checking" ||
      cachedState?.state === "downloading" ||
      cachedState?.state === "ready"
    ) {
      return;
    }
    if (Date.now() - lastCheckAt >= RESUME_RECHECK_MIN_MS) {
      void runCheck();
    }
  };
  document.addEventListener("visibilitychange", onVisibilityChange);

  const defaultMirrorConfig = (): UpdateMirrorConfig => ({
    mode: "auto",
    customUrl: "",
    builtinMirrors: [...BUILTIN_UPDATE_MIRRORS],
  });

  function parseMirrorJson(raw: string | undefined): UpdateMirrorConfig {
    if (!raw) return defaultMirrorConfig();
    const obj = JSON.parse(raw) as {
      error?: string;
      mode?: string;
      customUrl?: string;
      builtinMirrors?: unknown;
    };
    if (obj.error) throw new Error(obj.error);
    const mode: UpdateMirrorMode =
      obj.mode === "auto" || obj.mode === "direct" || obj.mode === "custom" ? obj.mode : "auto";
    return {
      mode,
      customUrl: typeof obj.customUrl === "string" ? obj.customUrl : "",
      builtinMirrors: Array.isArray(obj.builtinMirrors)
        ? obj.builtinMirrors.filter((x): x is string => typeof x === "string")
        : [...BUILTIN_UPDATE_MIRRORS],
    };
  }

  return {
    async get() {
      const fresh = parseNativeUpdateState(nativeBridge.getStateJson(), fallbackCurrent);
      if (fresh) cachedState = fresh;
      return cachedState;
    },
    check: runCheck,
    download() {
      nativeBridge.download();
    },
    install() {
      nativeBridge.install();
    },
    async getMirrorConfig() {
      if (!nativeBridge.getMirrorConfigJson) return defaultMirrorConfig();
      try {
        return parseMirrorJson(nativeBridge.getMirrorConfigJson());
      } catch {
        return defaultMirrorConfig();
      }
    },
    async setMirrorConfig(mode, customUrl) {
      if (!nativeBridge.setMirrorConfig) {
        throw new Error("当前安装包版本不支持自定义更新镜像，请升级一次后使用");
      }
      return parseMirrorJson(nativeBridge.setMirrorConfig(mode, customUrl));
    },
    onState(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    destroy() {
      if (disposed) return;
      disposed = true;
      window.clearTimeout(initialTimer);
      window.clearInterval(intervalTimer);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      if (win.__crossagentsAndroidUpdateState === onNativeUpdateState) {
        delete win.__crossagentsAndroidUpdateState;
      }
      resolveCheckWaiters(null);
      listeners.clear();
    },
  };
}
