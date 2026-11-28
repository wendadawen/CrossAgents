// An in-memory `bridge.connection` for the mock preview (`npm run preview:mock`) and page tests.
// Whether pairing works, why it fails and whether the tunnel drops are set by the options.

import type { ConnectionState, CrossAgentsBridge, PairStep, RemoteTarget } from "../bridge";

export type MockConnectionOptions = {
  bundledHub?: boolean;
  /** Start in remote mode, paired with this target. */
  paired?: RemoteTarget;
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

/** The mock `connection`; `#connect-page` plugs it into MockBridge. */
export function createMockConnection(options: MockConnectionOptions = {}): MockConnection {
  const stepMs = options.stepMs ?? 300;
  const stateListeners = new Set<(state: ConnectionState) => void>();
  const stepListeners = new Set<(step: PairStep) => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let state: ConnectionState = { mode: "local", bundledHub: options.bundledHub ?? true, defaultDeviceName: options.defaultDeviceName ?? "mock-pc-gui" };
  if (options.paired) {
    state = {
      ...state,
      mode: "remote",
      remote: { target: options.paired, via: options.via ?? "link", deviceName: state.defaultDeviceName, deviceId: "dev-mock", pairedAt: new Date().toISOString() },
      tunnel: { status: "connecting" },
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

  /** Brings the tunnel up, then drops or stops it as the options say. */
  const connect = () => {
    if (timer) clearTimeout(timer);
    set({ ...state, tunnel: { status: "connecting" } });
    timer = setTimeout(() => {
      if (state.mode !== "remote") return;
      if (options.offline) {
        set({ ...state, tunnel: { status: "offline", reason: options.offline.reason, stopped: !options.offline.retry } });
        if (options.offline.retry) timer = setTimeout(connect, 1_000);
        return;
      }
      const link = state.remote?.via === "link";
      set({ ...state, tunnel: link ? { status: "connected", localPort: 50123, path: options.path ?? "relay" } : { status: "connected", localPort: 50123 } });
      if (link && !options.path) timer = setTimeout(() => state.tunnel?.status === "connected" && set({ ...state, tunnel: { ...state.tunnel, path: "direct" } }), 2_000);
      if (options.revoked) {
        timer = setTimeout(() => set({ ...state, tunnel: { ...state.tunnel!, status: "offline", reason: REVOKED, stopped: true } }), stepMs);
      } else if (options.dropAfterMs !== undefined) {
        timer = setTimeout(() => {
          set({ ...state, tunnel: { ...state.tunnel!, status: "offline", reason: options.dropReason ?? "隧道已断开" } });
          timer = setTimeout(connect, 1_000);
        }, options.dropAfterMs);
      }
    }, stepMs);
  };
  const disconnect = () => {
    if (timer) clearTimeout(timer);
    timer = undefined;
  };
  if (state.mode === "remote") connect();

  return {
    get: async () => copy(),
    async pairCode(code, deviceName) {
      if (!code.trim().startsWith("ca1-")) throw new Error("这不是 CrossAgents 的配对码（配对码以 ca1- 开头）");
      step("redeem");
      await wait(stepMs * 2);
      if (options.codeError) throw new Error(options.codeError);
      disconnect();
      state = {
        ...state,
        mode: "remote",
        remote: { target: { host: "DESKTOP-CENTRE" }, via: "link", deviceName, deviceId: "dev-mock", pairedAt: new Date().toISOString() },
      };
      step("forward");
      connect();
      await wait(stepMs);
      step("check");
      return copy();
    },
    async use(mode) {
      if (mode === "remote" && !state.remote) throw new Error("还没有配对远程 hub");
      if (mode === "local") {
        disconnect();
        set({ ...state, mode, tunnel: undefined });
      } else {
        state = { ...state, mode };
        connect();
      }
      return copy();
    },
    async reconnect() {
      if (state.mode === "remote") connect();
      return copy();
    },
    async forget() {
      disconnect();
      set({ mode: "local", bundledHub: state.bundledHub, defaultDeviceName: state.defaultDeviceName });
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
