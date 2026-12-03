import assert from "node:assert/strict";
import { createServer, request } from "node:http";
import { test } from "node:test";
import { createRemoteBridge } from "../../src/remote/remoteBridge.ts";
import { DirectHttpTransport } from "../../src/remote/transport/directTransport.ts";
import { saveHubStore } from "../../src/remote/storage.ts";
import { hubRequest, resolveHubBinary, sleep, startRealHub } from "../e2e-real-hub/harness.mjs";

async function waitFor(predicate, label, timeout = 15_000) {
  const end = Date.now() + timeout;
  while (!predicate()) {
    if (Date.now() > end) throw new Error(`Timed out waiting for ${label}`);
    await sleep(25);
  }
}

async function networkProxy(hubPort) {
  const sockets = new Set();
  const paths = [];
  let offline = false;
  let holdInfo;
  let dropReply = false;
  const server = createServer(async (incoming, outgoing) => {
    paths.push([incoming.method, incoming.url]);
    if (offline) { incoming.socket.destroy(); return; }
    if (incoming.url === "/v1/info" && holdInfo) await holdInfo;
    if (outgoing.destroyed) return;
    const upstream = request({
      hostname: "127.0.0.1", port: hubPort, method: incoming.method,
      path: incoming.url, headers: incoming.headers,
    }, response => {
      if (dropReply && incoming.method === "POST" && incoming.url === "/v1/devices") {
        dropReply = false;
        response.resume();
        response.once("end", () => outgoing.destroy());
        return;
      }
      outgoing.writeHead(response.statusCode, response.headers);
      outgoing.flushHeaders();
      response.pipe(outgoing);
    });
    outgoing.on("close", () => upstream.destroy());
    upstream.on("error", () => outgoing.destroy());
    incoming.pipe(upstream);
  });
  server.on("connection", socket => {
    sockets.add(socket);
    socket.once("close", () => sockets.delete(socket));
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`, paths,
    disconnect() { offline = true; for (const socket of sockets) socket.destroy(); },
    reconnect() { offline = false; },
    holdProbe() {
      let release;
      holdInfo = new Promise(resolve => { release = resolve; });
      return () => { holdInfo = undefined; release(); };
    },
    loseNextCreateReply() { dropReply = true; },
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise(resolve => server.close(resolve));
    },
  };
}

export async function verifyMobileResume(hub) {
  const network = await networkProxy(hub.port);
  let bridge;
  const storage = new Map();
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
    getItem: key => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, value),
  } });
  const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
  const win = new EventTarget();
  globalThis.document = page;
  globalThis.window = win;
  const visibility = state => {
    page.visibilityState = state;
    page.dispatchEvent(new Event("visibilitychange"));
  };
  const createDevice = async (name, level = "read") => {
    const res = await hubRequest(hub.port, "POST", "/v1/devices", {
      token: hub.token, body: { name, level, os: "android" },
    });
    assert.equal(res.status, 200, res.text);
    return res.json();
  };
  try {
    const paired = await createDevice("Mobile recovery", "admin");
    saveHubStore({
      activeId: "mobile",
      hubs: [{ id: "mobile", mode: "direct", baseUrl: network.url, host: "Hub",
        deviceId: paired.device.id, token: paired.token, deviceName: paired.device.name,
        level: "admin", pairedAt: new Date().toISOString() }],
    });
    let dials = 0;
    bridge = createRemoteBridge("android", {
      connectTransport: async record => { dials++; return new DirectHttpTransport(record); },
    });
    const client = bridge.remoteClient;
    const events = [];
    bridge.onEvent(raw => events.push(JSON.parse(raw)));
    await waitFor(() => client.getSnapshot().phase === "connected", "initial handshake");
    const anchor = await createDevice("cursor anchor");
    await waitFor(() => events.some(e => e.data?.device?.id === anchor.device.id), "initial SSE cursor");
    const seq = events.at(-1).seq;

    // Short background: hold the real authenticated probe while a new write is requested.
    visibility("hidden");
    const release = network.holdProbe();
    visibility("visible");
    win.dispatchEvent(new Event("pageshow"));
    win.dispatchEvent(new Event("focus"));
    const sent = bridge.request("POST", "/v1/devices", JSON.stringify({ name: "after short sleep", level: "read" }));
    try {
      await waitFor(() => client.getSnapshot().phase === "connecting", "recovery barrier");
      assert.equal(network.paths.filter(([m, p]) => m === "POST" && p === "/v1/devices").length, 0);
    } finally { release(); }
    assert.equal((await sent).status, 200);
    assert.equal(dials, 1, "healthy transport should be reused");
    assert.ok(network.paths.some(([m, p]) => m === "GET" && p === `/v1/events?since=${seq}`));

    // Long background and a real loss of all client sockets. Hub writes while disconnected.
    visibility("hidden");
    network.disconnect();
    const missed = await createDevice("while network down");
    await sleep(15_200);
    assert.notEqual(client.getSnapshot().phase, "connected");
    network.reconnect();
    visibility("visible");
    win.dispatchEvent(new Event("online"));
    await waitFor(() => client.getSnapshot().phase === "connected", "network recovery");
    await waitFor(() => events.some(e => e.data?.device?.id === missed.device.id), "replayed SSE");
    assert.equal(events.filter(e => e.data?.device?.id === missed.device.id).length, 1);
    assert.equal(new Set(events.map(e => e.seq)).size, events.length);

    // Hub commits a real non-idempotent create, then TCP loses its response. No automatic replay.
    const before = network.paths.filter(([m,p]) => m === "POST" && p === "/v1/devices").length;
    network.loseNextCreateReply();
    const lost = await bridge.request("POST", "/v1/devices", JSON.stringify({ name: "committed once", level: "read" }));
    assert.equal(JSON.parse(lost.body).error.code, "outcome_unknown");
    await waitFor(() => client.getSnapshot().phase === "connected", "recovery after unknown outcome");
    assert.equal(network.paths.filter(([m,p]) => m === "POST" && p === "/v1/devices").length, before + 1);
    const devices = await hubRequest(hub.port, "GET", "/v1/devices", { token: hub.token });
    assert.equal(devices.json().devices.filter(d => d.name === "committed once").length, 1);

    // Authorization revoked during a network outage must terminate recovery on return.
    visibility("hidden");
    network.disconnect();
    const revoked = await hubRequest(hub.port, "DELETE", `/v1/devices/${paired.device.id}`, { token: hub.token });
    assert.equal(revoked.status, 200);
    network.reconnect();
    visibility("visible");
    win.dispatchEvent(new Event("online"));
    await waitFor(() => client.getSnapshot().phase === "unpaired", "revoked credential");
    assert.deepEqual(client.getSnapshot().hosts, []);
  } finally {
    bridge?.destroy();
    delete globalThis.document;
    delete globalThis.window;
    delete globalThis.localStorage;
    await network.close();
  }
}

if (import.meta.main) {
  test("mobile lifecycle against a real Hub, SQLite, HTTP/SSE and interrupted TCP sockets", { timeout: 60_000 }, async () => {
    const hub = await startRealHub(resolveHubBinary());
    try { await verifyMobileResume(hub); }
    finally { await hub.stop(); }
  });
}
