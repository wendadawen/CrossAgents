import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { createRemoteBridge } from "./remoteBridge.ts";
import { loadHubStore, saveHubStore } from "./storage.ts";
import { TransportError, type EventHandle, type HttpMethod, type HttpReply, type HubTransport } from "./transportContract.ts";
import type { PairingRecord } from "./types.ts";

function installMemoryStorage(): Map<string, string> {
  const map = new Map<string, string>();
  const mockStorage: Storage = {
    get length() { return map.size; },
    clear() { map.clear(); },
    getItem(key: string) { return map.has(key) ? (map.get(key) ?? null) : null; },
    key(index: number) { return [...map.keys()][index] ?? null; },
    removeItem(key: string) { map.delete(key); },
    setItem(key: string, value: string) { map.set(key, String(value)); },
  };
  Object.defineProperty(globalThis, "localStorage", {
    value: mockStorage,
    configurable: true,
    writable: true,
  });
  return map;
}

function makeRecord(id: string, host: string, overrides: Partial<PairingRecord> = {}): PairingRecord {
  return {
    id,
    hubId: `hub-${id}`,
    mode: "iroh",
    endpoint: `ep-${id}`,
    relay: "https://relay.example.com/",
    host,
    deviceId: `dev-${id}`,
    deviceName: "我的 Android",
    token: `cad_tok_${id}`,
    pairedAt: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

class MockHubTransport implements HubTransport {
  readonly mode = "iroh" as const;
  readonly connectedRelay = "https://relay.example.com/";
  closed = false;
  sseCancelled = false;
  subscribeError: TransportError | null = null;
  requests: Array<{ method: HttpMethod; path: string; body?: unknown }> = [];
  private handlers = new Map<string, (body?: unknown) => HttpReply | Promise<HttpReply>>();
  private onEv: ((raw: string) => void) | null = null;
  private onErr: ((err: TransportError) => void) | null = null;

  on(method: HttpMethod, path: string, fn: (body?: unknown) => HttpReply | Promise<HttpReply>) {
    this.handlers.set(`${method} ${path}`, fn);
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    this.requests.push({ method, path, body });
    const handler = this.handlers.get(`${method} ${path}`);
    if (handler) return handler(body);
    if (method === "GET" && path === "/v1/info") {
      return { status: 200, body: JSON.stringify({ hub_id: "hub-default", machine: { os: "macos", hostname: "default.local" }, summary: { waiting_count: 0, running_count: 0 } }) };
    }
    if (method === "GET" && path === "/v1/devices") {
      return { status: 200, body: JSON.stringify({ devices: [] }) };
    }
    if (method === "POST" && path === "/v1/devices/self/name") {
      const name = (body as { name?: string })?.name ?? "client";
      return { status: 200, body: JSON.stringify({ id: "dev-self", name, level: "write" }) };
    }
    if (method === "GET" && path === "/v1/link") {
      return { status: 200, body: JSON.stringify({ relay_url: this.connectedRelay, addrs: [] }) };
    }
    return { status: 200, body: "{}" };
  }

  async subscribeEvents(
    _since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    if (this.subscribeError) throw this.subscribeError;
    this.onEv = onEvent;
    this.onErr = onError;
    return {
      cancel: () => {
        this.sseCancelled = true;
      },
    };
  }

  emitEvent(event: Record<string, unknown>) {
    this.onEv?.(JSON.stringify(event));
  }

  emitError(err: TransportError) {
    this.onErr?.(err);
  }

  isClosed(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
  }
}

const flush = () => new Promise<void>((r) => setTimeout(r, 15));

beforeEach(() => {
  installMemoryStorage();
});

test("connectSlot revocation during subscribeEvents auto-removes host and NEVER overwrites to connected", async () => {
  const recA = makeRecord("mac-a", "Mac-A.local");
  saveHubStore({ activeId: "mac-a", hubs: [recA] });

  const transportA = new MockHubTransport();
  transportA.subscribeError = new TransportError("unauthorized", "设备授权已失效", 401);

  const phases: string[] = [];
  const bridge = createRemoteBridge("android", {
    autoConnect: false,
    connectTransport: async () => transportA,
  });
  const client = bridge.remoteClient!;
  client.onSnapshot((snap) => phases.push(snap.phase));

  await client.reconnectNow();
  await flush();

  const snap = client.getSnapshot();
  assert.equal(phases.includes("connected"), false, "revoked host must NEVER transition to connected");
  assert.equal(snap.phase, "unpaired");
  assert.equal(snap.pairing, null);
  assert.deepEqual(snap.hosts, []);
  assert.equal(snap.revokedNotice, "Hub「Mac-A」的客户端授权已被吊销，已自动移除");
  assert.equal(transportA.closed, true);
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });
});

test("revoking 1 of 2 connected hosts via device.revoked SSE removes only that host and switches to survivor", async () => {
  const recA = makeRecord("mac-a", "Mac-A.local");
  const recB = makeRecord("mac-b", "Mac-B.local");
  saveHubStore({ activeId: "mac-a", hubs: [recA, recB] });

  const tA = new MockHubTransport();
  const tB = new MockHubTransport();
  tA.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-a", machine: { os: "macos", hostname: "Mac-A.local" }, summary: { waiting_count: 1, running_count: 0 } }),
  }));
  tB.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-b", machine: { os: "macos", hostname: "Mac-B.local" }, summary: { waiting_count: 0, running_count: 2 } }),
  }));

  const bridge = createRemoteBridge("android", {
    connectTransport: async (rec) => (rec.id === "mac-a" ? tA : tB),
  });
  const client = bridge.remoteClient!;
  await flush();

  assert.equal(client.getSnapshot().activeHostId, "mac-a");
  assert.equal(client.getSnapshot().hosts?.length, 2);

  tA.emitEvent({ seq: 10, type: "device.revoked", data: { device: { id: "dev-mac-a" } } });
  await flush();

  const afterOne = client.getSnapshot();
  assert.equal(afterOne.phase, "connected");
  assert.equal(afterOne.activeHostId, "mac-b");
  assert.deepEqual(afterOne.hosts?.map((h) => h.id), ["mac-b"]);
  assert.equal(afterOne.revokedNotice, "Hub「Mac-A」的客户端授权已被吊销，已自动移除");
  assert.equal(tA.closed, true);
  assert.equal(tB.closed, false);
  assert.deepEqual(loadHubStore().hubs.map((h) => h.id), ["mac-b"]);

  tB.emitEvent({ seq: 11, type: "device.revoked", data: { device: { id: "dev-mac-b" } } });
  await flush();

  const afterAll = client.getSnapshot();
  assert.equal(afterAll.phase, "unpaired");
  assert.equal(afterAll.pairing, null);
  assert.deepEqual(afterAll.hosts, []);
  assert.equal(
    afterAll.revokedNotice,
    "Hub「Mac-A」的客户端授权已被吊销，已自动移除；Hub「Mac-B」的客户端授权已被吊销，已自动移除",
  );
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });

  client.dismissRevokedNotice();
  assert.equal(client.getSnapshot().revokedNotice, undefined);
  assert.equal((await bridge.connection!.get()).revokedNotice, undefined);
});

test("renameHost writes POST /v1/hub/name strictly and throws on 403 or offline without local alias fallback", async () => {
  const recA = makeRecord("mac-a", "OldMac.local");
  saveHubStore({ activeId: "mac-a", hubs: [recA] });

  const tA = new MockHubTransport();
  tA.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-a", machine: { os: "macos", hostname: "OldMac.local" }, summary: { waiting_count: 0, running_count: 0 } }),
  }));
  tA.on("POST", "/v1/hub/name", (body) => {
    const name = (body as { name: string }).name;
    return {
      status: 200,
      body: JSON.stringify({ hub_id: "hub-mac-a", machine: { os: "macos", hostname: name }, summary: { waiting_count: 0, running_count: 0 } }),
    };
  });

  const bridge = createRemoteBridge("android", {
    connectTransport: async () => tA,
  });
  const client = bridge.remoteClient!;
  await flush();

  await client.renameHost("mac-a", "Studio-Mac");
  let snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].rawHost, "Studio-Mac");
  assert.equal(snap.hosts?.[0].name, "Studio-Mac");
  assert.equal(loadHubStore().hubs[0].host, "Studio-Mac");

  // Non-admin 403 -> strictly throws real error and does NOT mutate local name!
  tA.on("POST", "/v1/hub/name", () => ({
    status: 403,
    body: JSON.stringify({ error: { code: "forbidden", message: "admin required" } }),
  }));
  await assert.rejects(() => client.renameHost("mac-a", "MyLocalRemark"), /admin required/);
  snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].name, "Studio-Mac");

  // Direct bridge.request POST /v1/hub/name updates canonical host name immediately
  tA.on("POST", "/v1/hub/name", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-a", machine: { os: "macos", hostname: "Canonical-Mac" }, summary: { waiting_count: 0, running_count: 0 } }),
  }));
  await bridge.request("POST", "/v1/hub/name", JSON.stringify({ name: "Canonical-Mac" }));
  snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].rawHost, "Canonical-Mac");
  assert.equal(snap.hosts?.[0].name, "Canonical-Mac");
});

test("setClientName persists and broadcasts POST /v1/devices/self/name, and hub.changed with UUID refreshes /v1/info", async () => {
  const recA = makeRecord("mac-a", "Mac-A.local");
  const recB = makeRecord("mac-b", "Mac-B.local");
  saveHubStore({ activeId: "mac-a", hubs: [recA, recB] });

  const tA = new MockHubTransport();
  const tB = new MockHubTransport();
  let hostAName = "Mac-A.local";
  tA.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-a", machine: { os: "macos", hostname: hostAName }, summary: { waiting_count: 0, running_count: 0 } }),
  }));
  tB.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ hub_id: "hub-mac-b", machine: { os: "linux", hostname: "Mac-B.local" }, summary: { waiting_count: 0, running_count: 0 } }),
  }));

  const bridge = createRemoteBridge("android", {
    connectTransport: async (rec) => (rec.id === "mac-a" ? tA : tB),
  });
  const client = bridge.remoteClient!;
  await flush();

  await client.setClientName("我的主力手机");
  assert.equal(client.getClientName(), "我的主力手机");
  assert.equal((await bridge.connection!.get()).clientName, "我的主力手机");
  assert.ok(tA.requests.some((r) => r.method === "POST" && r.path === "/v1/devices/self/name"));
  assert.ok(tB.requests.some((r) => r.method === "POST" && r.path === "/v1/devices/self/name"));
  assert.equal(client.getSnapshot().hosts?.[0].deviceName, "我的主力手机");
  assert.equal(client.getSnapshot().hosts?.[1].deviceName, "我的主力手机");

  // Hub emits hub.changed with hub_id UUID (NOT "local") -> triggers debounced /v1/info refresh
  hostAName = "Renamed-By-Other-Client";
  tA.emitEvent({ seq: 20, type: "hub.changed", data: { id: "hub-mac-a" } });
  await new Promise<void>((r) => setTimeout(r, 320));
  assert.equal(client.getSnapshot().hosts?.[0].name, "Renamed-By-Other-Client");
});

test("401 during background status poll auto-removes host and cancelled dial does not trigger offline loop", async () => {
  const recA = makeRecord("mac-a", "Mac-A.local");
  saveHubStore({ activeId: "mac-a", hubs: [recA] });

  const tA = new MockHubTransport();
  tA.on("GET", "/v1/info", () => {
    throw new TransportError("unauthorized", "revoked during poll", 401);
  });

  const bridge = createRemoteBridge("android", {
    connectTransport: async () => tA,
  });
  await flush();

  const snap = bridge.remoteClient!.getSnapshot();
  assert.equal(snap.phase, "unpaired");
  assert.equal(snap.revokedNotice, "Hub「Mac-A」的客户端授权已被吊销，已自动移除");

  saveHubStore({ activeId: "mac-b", hubs: [makeRecord("mac-b", "Mac-B.local")] });
  const bridge2 = createRemoteBridge("android", {
    autoConnect: false,
    connectTransport: async () => {
      throw new TransportError("cancelled", "连接已被新会话取代");
    },
  });
  await bridge2.remoteClient!.reconnectNow();
  assert.equal(bridge2.remoteClient!.getSnapshot().phase, "connecting");
});

test("destroy() detaches the browser lifecycle listeners and androidUpdater listeners", () => {
  installMemoryStorage();
  const added: Array<[string, unknown]> = [];
  const removed: Array<[string, unknown]> = [];
  const docAdded: Array<[string, unknown]> = [];
  const docRemoved: Array<[string, unknown]> = [];
  const origDoc = Object.getOwnPropertyDescriptor(globalThis, "document");
  const target: Record<string, unknown> = {
    CrossAgentsAndroidUpdater: {
      getStateJson: () => '{"state":"idle","current":"0.6.6"}',
      check: () => {},
      download: () => {},
      install: () => {},
    },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 2,
    clearInterval: () => {},
    addEventListener: (type: string, fn: unknown) => void added.push([type, fn]),
    removeEventListener: (type: string, fn: unknown) => void removed.push([type, fn]),
  };
  Object.defineProperty(globalThis, "window", { value: target, configurable: true });
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: {
      visibilityState: "visible",
      addEventListener: (type: string, fn: unknown) => void docAdded.push([type, fn]),
      removeEventListener: (type: string, fn: unknown) => void docRemoved.push([type, fn]),
    },
  });
  try {
    const bridge = createRemoteBridge("android", { autoConnect: false });
    assert.equal(added.length > 0, true);
    assert.equal(docAdded.some(([t]) => t === "visibilitychange"), true);
    assert.equal(typeof target.__crossagentsAndroidUpdateState, "function");
    bridge.destroy();
    assert.deepEqual(removed, added);
    assert.deepEqual(docRemoved, docAdded);
    assert.equal(target.__crossagentsAndroidUpdateState, undefined);
  } finally {
    Reflect.deleteProperty(globalThis, "window");
    if (origDoc) Object.defineProperty(globalThis, "document", origDoc);
    else Reflect.deleteProperty(globalThis, "document");
  }
});
