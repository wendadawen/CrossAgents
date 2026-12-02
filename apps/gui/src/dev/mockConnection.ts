// An in-memory `bridge.connection` for the mock preview (`npm run preview:mock`) and page tests.
// Whether pairing works, why it fails and whether the tunnel drops are set by the options.

import type { ConnectionState, CrossAgentsBridge, PairStep } from "../bridge";
import type { HostSummary } from "../hostTypes";

export type MockConnectionOptions = {
  /** Start with this paired host active. */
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
  clientName?: string;
};

export type MockConnection = NonNullable<CrossAgentsBridge["connection"]>;

const REVOKED = "这台设备已被吊销或 token 失效，请重新配对";

function makeHost(
  id: string,
  host: string,
  via: "link" | "direct",
  deviceName: string,
  hubId: string,
): HostSummary {
  return {
    id,
    hubId,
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
  const initialClientName = options.clientName ?? "mock-pc-gui";
  const stateListeners = new Set<(state: ConnectionState) => void>();
  const stepListeners = new Set<(step: PairStep) => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  let state: ConnectionState = {
    activeHostId: "",
    hosts: [],
    clientName: initialClientName,
  };
  if (options.paired) {
    const host = makeHost("dev-mock", options.paired.host, options.via ?? "link", initialClientName, "hub-mock");
    state = {
      ...state,
      activeHostId: host.id,
      hosts: [host],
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

  /** Brings a host's connection up, then drops or stops it as the options say. */
  const connect = (hostId: string) => {
    if (timer) clearTimeout(timer);
    patchHost(hostId, { status: "connecting", reason: undefined, stopped: undefined });
    timer = setTimeout(() => {
      const target = state.hosts.find((h) => h.id === hostId);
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
  if (activeHost()) connect(state.activeHostId);

  return {
    get: async () => copy(),
    async setClientName(name) {
      const clean = name.trim();
      if (!clean) throw new Error("客户端名称不能为空");
      set({
        ...state,
        clientName: clean,
        hosts: state.hosts.map((h) => (h.status === "connected" ? { ...h, deviceName: clean } : h)),
      });
      return copy();
    },
    async pairCode(code, deviceName) {
      if (!code.trim().startsWith("ca1-")) throw new Error("这不是 CrossAgents 的配对码（配对码以 ca1- 开头）");
      step("redeem");
      await wait(stepMs * 2);
      if (options.codeError) throw new Error(options.codeError);
      disconnect();
      const host = makeHost(
        "dev-mock",
        "DESKTOP-HUB",
        "link",
        deviceName?.trim() || state.clientName,
        "hub-mock",
      );
      const others = state.hosts.filter((h) => h.id !== host.id);
      state = {
        ...state,
        activeHostId: host.id,
        hosts: [...others, host],
      };
      step("forward");
      connect(host.id);
      await wait(stepMs);
      step("check");
      return copy();
    },
    async switchHost(hostId) {
      const target = state.hosts.find((h) => h.id === hostId);
      if (!target) throw new Error(`未知主机: ${hostId}`);
      set({ ...state, activeHostId: hostId });
      if (target.status !== "connected") connect(hostId);
      return copy();
    },
    async renameHost(hostId, name) {
      const target = state.hosts.find((h) => h.id === hostId);
      if (!target) throw new Error(`未知主机: ${hostId}`);
      if (target.status !== "connected") throw new Error("主机当前离线，无法重命名");
      const trimmed = name.trim();
      set({
        ...state,
        hosts: state.hosts.map((h) =>
          h.id === hostId ? { ...h, name: trimmed || h.rawHost, rawHost: trimmed || h.rawHost } : h,
        ),
      });
      return copy();
    },
    async reconnectHost(hostId) {
      const target = state.hosts.find((h) => h.id === hostId);
      if (target) connect(hostId);
      return copy();
    },
    async forgetHost(hostId) {
      const remaining = state.hosts.filter((h) => h.id !== hostId);
      const nextActive = state.activeHostId === hostId ? (remaining[0]?.id ?? "") : state.activeHostId;
      if (state.activeHostId === hostId) disconnect();
      set({ ...state, activeHostId: nextActive, hosts: remaining });
      return copy();
    },
    async dismissRevokedNotice() {
      const { revokedNotice: _drop, ...rest } = state;
      set(rest);
      return copy();
    },
    onState(listener) {
      stateListeners.add(listener);
      return () => { stateListeners.delete(listener); };
    },
    onPairStep(listener) {
      stepListeners.add(listener);
      return () => { stepListeners.delete(listener); };
    },
  };
}
