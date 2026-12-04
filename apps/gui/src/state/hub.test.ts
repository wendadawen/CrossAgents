import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, CrossAgentsBridge } from "../bridge";
import type { RosterEntry } from "@bindings/RosterEntry";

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
const { HUB_KEYS, hubStore, peekHubResource } = await import("./hubCacheStore.ts");

test("persisted SSE activity survives stale roster reads, while host switches isolate clocks and preserve parked seq", async () => {
  let onState: ((state: ConnectionState) => void) | undefined;
  let onEvent: ((raw: string) => void) | undefined;
  let onStatus: ((status: string) => void) | undefined;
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
  const flush = () => new Promise<void>(resolve => setImmediate(resolve));
  const roster: RosterEntry = {
    id: "same-id", name: "Agent", name_source: "chosen", plugin: "claude",
    driver: null, model: null, home: "/repo", cwd: "/repo", config: {}, status: "idle",
    created_at: "2026-12-01T00:00:00Z", updated_at: "2026-12-01T00:00:00Z",
    topic: null, archived_at: null, session_domain: "solo", team_work_id: null,
    last_activity_at: null, unguarded: false, delivery: { state: "idle", queued: 0 }, now: null,
  };
  const json = (body: unknown) => ({ status: 200, body: JSON.stringify(body) });
  const pendingRosters: ((response: ReturnType<typeof json>) => void)[] = [];
  let rosterReads = 0;
  const answerRoster = (last_activity_at: string | null) => {
    const respond = pendingRosters.shift();
    assert.ok(respond, "expected an in-flight roster request");
    respond(json({ agents: [{ ...roster, last_activity_at }] }));
  };
  const currentActivity = () => peekHubResource<RosterEntry[]>(HUB_KEYS.agents)?.[0]?.last_activity_at;
  const output = (seq: number, ts: string) => onEvent?.(JSON.stringify({
    seq, id: "e" + seq, ts, schema: 1, type: "agent.output", data: { id: roster.id, stream: "text", text: "token" },
  }));
  const bridge = {
    request: async (_method: string, path: string) => {
      if (path === "/v1/agents") {
        rosterReads++;
        return new Promise<ReturnType<typeof json>>(resolve => pendingRosters.push(resolve));
      }
      if (path === "/v1/info") return json({ api: "v4", features: [] });
      return json({ plugins: [], items: [] });
    },
    startEvents() {},
    onStatus: (cb: (status: string) => void) => {
      onStatus = cb;
      return () => {};
    },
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

    // Live events can arrive during the first roster request.
    onStatus?.("connected");
    await flush();
    assert.equal(rosterReads, 1);
    const earlier = "2026-12-01T00:00:00.123456788Z";
    const later = "2026-12-01T00:00:00.123456789Z";
    output(1, earlier);
    output(2, later);
    output(3, earlier); // A replayed older instant has a later sequence.
    answerRoster(null);
    await flush();
    assert.equal(currentActivity(), later);

    // A token burst neither invalidates the roster nor creates another HTTP read.
    for (let seq = 4; seq < 40; seq++) output(seq, later);
    hubStore.cache.peek(HUB_KEYS.agents)?.ensure();
    await flush();
    assert.equal(rosterReads, 1);

    // A refresh started before a more recent event cannot replace the live clock.
    const refreshing = hubStore.cache.refresh(HUB_KEYS.agents);
    await flush();
    assert.equal(rosterReads, 2);
    const hostAActivity = "2026-12-01T00:00:00.123456790Z";
    output(40, hostAActivity);
    answerRoster(earlier);
    await refreshing;
    assert.equal(currentActivity(), hostAActivity);

    // Host A advances to seq=42
    onEvent?.(JSON.stringify({ seq: 42, id: "e1", ts: "2026-12-01T00:00:00Z", schema: 1, type: "hub.changed", data: { id: "host-a" } }));
    assert.equal(hubEventBus.getLatestSeq(), 42);
    const oldHostRefresh = hubStore.cache.refresh(HUB_KEYS.agents);
    await flush();
    assert.equal(rosterReads, 3);

    // Switch to Host B: seq resets to 0, Host A is parked with seq=42
    currentState = { ...currentState, activeHostId: "host-b" };
    onState?.(currentState);
    assert.equal(hubEventBus.getLatestSeq(), 0);
    assert.equal(currentActivity(), undefined);

    // The same agent ID on another Hub must get its own persisted time.
    onStatus?.("connected");
    await flush();
    assert.equal(rosterReads, 4);
    answerRoster(hostAActivity);
    await oldHostRefresh;
    assert.equal(currentActivity(), undefined, "a delayed response from Host A must not seed Host B");
    const hostBActivity = "2026-11-30T23:59:59.000000001Z";
    answerRoster(hostBActivity);
    await flush();
    assert.equal(currentActivity(), hostBActivity);

    // Host B advances to seq=7
    onEvent?.(JSON.stringify({ seq: 7, id: "e2", ts: "2026-12-01T00:00:01Z", schema: 1, type: "hub.changed", data: { id: "host-b" } }));
    assert.equal(hubEventBus.getLatestSeq(), 7);

    // Switch back to Host A: parked.seq (42) must NOT be clobbered to 0 by onHubReset!
    currentState = { ...currentState, activeHostId: "host-a" };
    onState?.(currentState);
    assert.equal(hubEventBus.getLatestSeq(), 42);
    assert.equal(currentActivity(), hostAActivity);
  } finally {
    delete winObj.crossagents;
  }
});
