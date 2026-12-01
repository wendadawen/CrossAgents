import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { createRemoteBridge } from "./remoteBridge.ts";
import { loadHubStore, saveHubStore } from "./storage.ts";
import { TransportError, type EventHandle, type HttpMethod, type HttpReply, type HubTransport } from "./transport/types.ts";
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
    mode: "iroh",
    endpoint: `ep-${id}`,
    relay: "https://relay.example.com/",
    host,
    deviceId: `dev-${id}`,
    deviceName: "My Android",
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
      return { status: 200, body: JSON.stringify({ machine: { os: "macos", hostname: "default.local" }, summary: { waiting_count: 0, running_count: 0 } }) };
    }
    if (method === "GET" && path === "/v1/devices") {
      return { status: 200, body: JSON.stringify({ devices: [] }) };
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
  assert.equal(snap.revokedNotice, "主机「Mac-A」的设备授权已被吊销，已自动移除");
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
    body: JSON.stringify({ machine: { os: "macos", hostname: "Mac-A.local" }, summary: { waiting_count: 1, running_count: 0 } }),
  }));
  tB.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ machine: { os: "macos", hostname: "Mac-B.local" }, summary: { waiting_count: 0, running_count: 2 } }),
  }));

  const bridge = createRemoteBridge("android", {
    connectTransport: async (rec) => (rec.id === "mac-a" ? tA : tB),
  });
  const client = bridge.remoteClient!;
  await flush();

  assert.equal(client.getSnapshot().activeHostId, "mac-a");
  assert.equal(client.getSnapshot().hosts?.length, 2);

  // Revoke Mac A via SSE
  tA.emitEvent({ seq: 10, type: "device.revoked", data: { device: { id: "dev-mac-a" } } });
  await flush();

  const afterOne = client.getSnapshot();
  assert.equal(afterOne.phase, "connected");
  assert.equal(afterOne.activeHostId, "mac-b");
  assert.deepEqual(afterOne.hosts?.map((h) => h.id), ["mac-b"]);
  assert.equal(afterOne.revokedNotice, "主机「Mac-A」的设备授权已被吊销，已自动移除");
  assert.equal(tA.closed, true);
  assert.equal(tB.closed, false);
  assert.deepEqual(loadHubStore().hubs.map((h) => h.id), ["mac-b"]);

  // Now revoke Mac B too -> transitions to unpaired with chained notice preserved for PairingGate
  tB.emitEvent({ seq: 11, type: "device.revoked", data: { device: { id: "dev-mac-b" } } });
  await flush();

  const afterAll = client.getSnapshot();
  assert.equal(afterAll.phase, "unpaired");
  assert.equal(afterAll.pairing, null);
  assert.deepEqual(afterAll.hosts, []);
  assert.equal(
    afterAll.revokedNotice,
    "主机「Mac-A」的设备授权已被吊销，已自动移除；主机「Mac-B」的设备授权已被吊销，已自动移除",
  );
  assert.deepEqual(loadHubStore(), { activeId: "", hubs: [] });

  // Dismissing notice clears it on both remoteClient snapshot and connection state
  client.dismissRevokedNotice?.();
  assert.equal(client.getSnapshot().revokedNotice, undefined);
  assert.equal((await bridge.connection!.get()).revokedNotice, undefined);
});

test("renameHost writes POST /v1/hub/name canonically and clears stale alias; falls back on 403", async () => {
  const recA = makeRecord("mac-a", "OldMac.local", { alias: "StaleAlias" });
  saveHubStore({ activeId: "mac-a", hubs: [recA] });

  const tA = new MockHubTransport();
  tA.on("GET", "/v1/info", () => ({
    status: 200,
    body: JSON.stringify({ machine: { os: "macos", hostname: "OldMac.local" }, summary: { waiting_count: 0, running_count: 0 } }),
  }));
  tA.on("POST", "/v1/hub/name", (body) => {
    const name = (body as { name: string }).name;
    return {
      status: 200,
      body: JSON.stringify({ machine: { os: "macos", hostname: name }, summary: { waiting_count: 0, running_count: 0 } }),
    };
  });

  const bridge = createRemoteBridge("android", {
    connectTransport: async () => tA,
  });
  const client = bridge.remoteClient!;
  await flush();

  await client.renameHost!("mac-a", "Studio-Mac");
  let snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].rawHost, "Studio-Mac");
  assert.equal(snap.hosts?.[0].name, "Studio-Mac");
  assert.equal(snap.hosts?.[0].alias, undefined);
  assert.equal(loadHubStore().hubs[0].alias, undefined);
  assert.equal(loadHubStore().hubs[0].host, "Studio-Mac");

  // Non-admin 403 -> falls back to local alias
  tA.on("POST", "/v1/hub/name", () => ({
    status: 403,
    body: JSON.stringify({ error: { code: "forbidden", message: "admin required" } }),
  }));
  await client.renameHost!("mac-a", "MyLocalRemark");
  snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].alias, "MyLocalRemark");
  assert.equal(snap.hosts?.[0].name, "MyLocalRemark");

  // Direct bridge.request POST /v1/hub/name (as called by Devices.tsx) clears stale alias immediately
  tA.on("POST", "/v1/hub/name", () => ({
    status: 200,
    body: JSON.stringify({ machine: { os: "macos", hostname: "Canonical-Mac" }, summary: { waiting_count: 0, running_count: 0 } }),
  }));
  await bridge.request("POST", "/v1/hub/name", JSON.stringify({ name: "Canonical-Mac" }));
  snap = client.getSnapshot();
  assert.equal(snap.hosts?.[0].rawHost, "Canonical-Mac");
  assert.equal(snap.hosts?.[0].name, "Canonical-Mac");
  assert.equal(snap.hosts?.[0].alias, undefined);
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
  assert.equal(snap.revokedNotice, "主机「Mac-A」的设备授权已被吊销，已自动移除");

  // Cancelled dial keeps phase connecting without turning into offline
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
