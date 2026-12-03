import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, CrossAgentsBridge } from "../bridge";

function stubDom() {
  const winListeners = new Map<string, Set<() => void>>();
  const docListeners = new Map<string, Set<() => void>>();
  const storage = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (k: string) => storage.get(k) ?? null,
      setItem: (k: string, v: string) => void storage.set(k, String(v)),
      removeItem: (k: string) => void storage.delete(k),
      clear: () => storage.clear(),
    },
  });
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: {
      visibilityState: "visible",
      addEventListener: (type: string, fn: () => void) => {
        if (!docListeners.has(type)) docListeners.set(type, new Set());
        docListeners.get(type)!.add(fn);
      },
      removeEventListener: (type: string, fn: () => void) => docListeners.get(type)?.delete(fn),
    },
  });
  const winObj: Record<string, unknown> = {
    addEventListener: (type: string, fn: () => void) => {
      if (!winListeners.has(type)) winListeners.set(type, new Set());
      winListeners.get(type)!.add(fn);
    },
    removeEventListener: (type: string, fn: () => void) => winListeners.get(type)?.delete(fn),
  };
  Object.defineProperty(globalThis, "window", { configurable: true, value: winObj });
  return winObj;
}

const g = globalThis as Record<string, unknown>;
g.__BUILD__ ??= { dev: false, target: "desktop" };
g.__MOCK__ ??= false;

const winObj = stubDom();
const { startEvents } = await import("./hub.ts");
const { hubEventBus } = await import("../hubEvents.ts");

test("switching hosts preserves parked seq across hubStore.cache.resetAll()", async () => {
  let onState: ((state: ConnectionState) => void) | undefined;
  let onEvent: ((raw: string) => void) | undefined;
  const hostA = {
    id: "host-a",
    name: "Host A",
    rawHost: "Host-A.local",
    status: "connected" as const,
    waitingCount: 0,
    runningCount: 0,
    via: "link" as const,
    deviceId: "d1",
    deviceName: "Client",
    pairedAt: "2026-12-01T00:00:00Z",
  };
  const hostB = { ...hostA, id: "host-b", name: "Host B" };
  let currentState: ConnectionState = {
    activeHostId: "host-a",
    hosts: [hostA, hostB],
    clientName: "Client",
  };
  const bridge = {
    request: async () => ({ status: 200, body: "{}" }),
    startEvents() {},
    onStatus: () => () => {},
    onEvent: (cb: (raw: string) => void) => {
      onEvent = cb;
      return () => {};
    },
    connection: {
      get: async () => currentState,
      onState: (cb: (s: ConnectionState) => void) => {
        onState = cb;
        return () => {};
      },
    },
  } as unknown as CrossAgentsBridge;

  winObj.crossagents = bridge;
  try {
    startEvents();
    await Promise.resolve();

    // Host A advances to seq=42
    onEvent?.(JSON.stringify({ seq: 42, id: "e1", ts: "2026-12-01T00:00:00Z", schema: 1, type: "hub.changed", data: { id: "host-a" } }));
    assert.equal(hubEventBus.getLatestSeq(), 42);

    // Switch to Host B: seq resets to 0, Host A is parked with seq=42
    currentState = { ...currentState, activeHostId: "host-b" };
    onState?.(currentState);
    assert.equal(hubEventBus.getLatestSeq(), 0);

    // Host B advances to seq=7
    onEvent?.(JSON.stringify({ seq: 7, id: "e2", ts: "2026-12-01T00:00:01Z", schema: 1, type: "hub.changed", data: { id: "host-b" } }));
    assert.equal(hubEventBus.getLatestSeq(), 7);

    // Switch back to Host A: parked.seq (42) must NOT be clobbered to 0 by onHubReset!
    currentState = { ...currentState, activeHostId: "host-a" };
    onState?.(currentState);
    assert.equal(hubEventBus.getLatestSeq(), 42);
  } finally {
    delete winObj.crossagents;
  }
});
