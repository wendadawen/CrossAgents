// An in-memory `bridge.connection` for the mock preview (`npm run preview:mock`) and page tests.
// Whether pairing works, why it fails and whether the tunnel drops are set by the options.

import type { ConnectionState, CrossAgentsBridge, PairStep } from "../bridge";
import type { HostSummary } from "../hostTypes";

export type MockConnectionOptions = {
  bundledHub?: boolean;
  /** Start with this paired remote host active. */
  paired?: { host: string };
  /** Pairing by code fails with this reason (as crossagents-link would say). */
  codeError?: string;
  /** Pairing mode (`link` hole-punching or `direct`); `path` is what link settles on. */
  via?: "link" | "direct";
  path?: "direct" | "relay";
  /** The tunnel drops this many ms after connecting, with `dropReason`. */
  dropAfterMs?: number;
  dropReason?: string;
  /** The tunnel stops for good after connecting: the device was revoked. */
  revoked?: boolean;
  /** The tunnel never comes up: it answers `offline` with this reason. `retry` keeps trying. */
  offline?: { reason: string; retry?: boolean };
  /** How long each pairing step takes. */
  stepMs?: number;
  defaultDeviceName?: string;
};

export type MockConnection = NonNullable<CrossAgentsBridge["connection"]>;

const REVOKED = "这台设备已被吊销或 token 失效，请重新配对";

function makeLocalHost(bundledHub: boolean, defaultDeviceName: string): HostSummary {
  return {
    id: "local",
    kind: "local",
    name: defaultDeviceName,
    rawHost: defaultDeviceName,
    status: bundledHub ? "connected" : "offline",
    path: "local",
    waitingCount: 0,
    runningCount: 0,
  };
}

function makeRemoteHost(
  id: string,
  host: string,
  via: "link" | "direct",
  deviceName: string,
): HostSummary {
  return {
    id,
    kind: "remote",
    name: host,
    rawHost: host,
    status: "connecting",
    via,
    deviceName,
    deviceId: id,
    pairedAt: new Date().toISOString(),
    waitingCount: 0,
    runningCount: 0,
  };
}

/** The mock `connection`; `#connect-page` plugs it into MockBridge. */
export function createMockConnection(options: MockConnectionOptions = {}): MockConnection {
  const stepMs = options.stepMs ?? 300;
  const bundledHub = options.bundledHub ?? true;
  const defaultDeviceName = options.defaultDeviceName ?? "mock-pc-gui";
  const stateListeners = new Set<(state: ConnectionState) => void>();
  const stepListeners = new Set<(step: PairStep) => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  const initialHosts: HostSummary[] = [makeLocalHost(bundledHub, defaultDeviceName)];
  let state: ConnectionState = {
    bundledHub,
    activeHostId: "local",
    hosts: initialHosts,
    defaultDeviceName,
  };
  if (options.paired) {
    const remoteHost = makeRemoteHost("dev-mock", options.paired.host, options.via ?? "link", defaultDeviceName);
    state = {
      ...state,
      activeHostId: remoteHost.id,
      hosts: [...initialHosts, remoteHost],
    };
  }

  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const copy = (): ConnectionState => structuredClone(state);
  const set = (next: ConnectionState) => {
    state = next;
    for (const listener of stateListeners) listener(copy());
  };
  const step = (s: PairStep) => {
    for (const listener of stepListeners) listener(s);
  };
  const patchHost = (hostId: string, patch: Partial<HostSummary>) => {
    set({
      ...state,
      hosts: state.hosts.map((h) => (h.id === hostId ? { ...h, ...patch } : h)),
    });
  };
  const activeHost = () => state.hosts.find((h) => h.id === state.activeHostId);

  /** Brings a remote host's tunnel up, then drops or stops it as the options say. */
  const connect = (hostId: string) => {
    if (timer) clearTimeout(timer);
    patchHost(hostId, { status: "connecting", reason: undefined, stopped: undefined });
    timer = setTimeout(() => {
      const target = state.hosts.find((h) => h.id === hostId && h.kind === "remote");
      if (!target) return;
      if (options.offline) {
        patchHost(hostId, {
          status: options.offline.retry ? "offline" : "revoked",
          reason: options.offline.reason,
          stopped: !options.offline.retry,
        });
        if (options.offline.retry) timer = setTimeout(() => connect(hostId), 1_000);
        return;
      }
      const link = target.via === "link";
      patchHost(hostId, {
        status: "connected",
        path: link ? (options.path ?? "relay") : "direct",
        reason: undefined,
        stopped: undefined,
      });
      if (link && !options.path) {
        timer = setTimeout(() => {
          const cur = state.hosts.find((h) => h.id === hostId);
          if (cur?.status === "connected") patchHost(hostId, { path: "direct" });
        }, 2_000);
      }
      if (options.revoked) {
        timer = setTimeout(() => patchHost(hostId, { status: "revoked", reason: REVOKED, stopped: true }), stepMs);
      } else if (options.dropAfterMs !== undefined) {
        timer = setTimeout(() => {
          patchHost(hostId, { status: "offline", reason: options.dropReason ?? "隧道已断开" });
          timer = setTimeout(() => connect(hostId), 1_000);
        }, options.dropAfterMs);
      }
    }, stepMs);
  };
  const disconnect = () => {
    if (timer) clearTimeout(timer);
    timer = undefined;
  };
  if (activeHost()?.kind === "remote") connect(state.activeHostId);

  return {
    get: async () => copy(),
    async pairCode(code, deviceName) {
      if (!code.trim().startsWith("ca1-")) throw new Error("这不是 CrossAgents 的配对码（配对码以 ca1- 开头）");
      step("redeem");
      await wait(stepMs * 2);
      if (options.codeError) throw new Error(options.codeError);
      disconnect();
      const remoteHost = makeRemoteHost("dev-mock", "DESKTOP-CENTRE", "link", deviceName);
      const others = state.hosts.filter((h) => h.id !== remoteHost.id);
      state = {
        ...state,
        activeHostId: remoteHost.id,
        hosts: [...others, remoteHost],
      };
      step("forward");
      connect(remoteHost.id);
      await wait(stepMs);
      step("check");
      return copy();
    },
    async switchHost(hostId) {
      const target = state.hosts.find((h) => h.id === hostId);
      if (!target) throw new Error(`未知主机: ${hostId}`);
      if (target.kind === "local") {
        disconnect();
        set({ ...state, activeHostId: hostId });
      } else {
        set({ ...state, activeHostId: hostId });
        if (target.status !== "connected") connect(hostId);
      }
      return copy();
    },
    async renameHost(hostId, alias) {
      const trimmed = alias.trim();
      set({
        ...state,
        hosts: state.hosts.map((h) => {
          if (h.id !== hostId) return h;
          const { alias: _prev, ...rest } = h;
          return trimmed ? { ...rest, alias: trimmed, name: trimmed } : { ...rest, name: h.rawHost };
        }),
      });
      return copy();
    },
    async reconnectHost(hostId) {
      const target = state.hosts.find((h) => h.id === hostId && h.kind === "remote");
      if (target) connect(hostId);
      return copy();
    },
    async forgetHost(hostId) {
      disconnect();
      const hosts = state.hosts.filter((h) => h.id !== hostId);
      const activeHostId = state.activeHostId === hostId ? (hosts[0]?.id ?? "local") : state.activeHostId;
      set({ ...state, activeHostId, hosts });
      return copy();
    },
    async dismissRevokedNotice() {
      const { revokedNotice: _drop, ...rest } = state;
      set(rest);
      return copy();
    },
    onState(listener) {
      stateListeners.add(listener);
      return () => stateListeners.delete(listener);
    },
    onPairStep(listener) {
      stepListeners.add(listener);
      return () => stepListeners.delete(listener);
    },
  };
}
