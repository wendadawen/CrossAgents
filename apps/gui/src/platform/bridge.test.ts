import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, CrossAgentsBridge, RemoteClientSnapshot } from "../bridge";
import { startHubBridgeEvents } from "./bridge.ts";

test("startHubBridgeEvents returns false when no bridge is supplied", () => {
  assert.equal(
    startHubBridgeEvents(
      { onSnapshot() {}, onConnection() {}, onStatus() {}, onEvent() {} },
      undefined,
    ),
    false,
  );
});

test("startHubBridgeEvents subscribes before startEvents and seeds initial remote snapshot", () => {
  const order: string[] = [];
  const snap: RemoteClientSnapshot = { platform: "web", phase: "connected", detail: "", pairing: null };
  const bridge = {
    request: async () => ({ status: 200, body: "" }),
    startEvents: () => order.push("startEvents"),
    onEvent: () => {
      order.push("onEvent");
      return () => {};
    },
    onStatus: () => {
      order.push("onStatus");
      return () => {};
    },
    remoteClient: {
      platform: "web",
      getSnapshot: () => snap,
      onSnapshot: () => () => {},
    },
  } as unknown as CrossAgentsBridge;

  let seen: RemoteClientSnapshot | undefined;
  const ok = startHubBridgeEvents(
    {
      onSnapshot: (s) => {
        seen = s;
        order.push("onSnapshot");
      },
      onConnection() {},
      onStatus() {},
      onEvent() {},
    },
    bridge,
  );
  assert.equal(ok, true);
  assert.equal(seen, snap);
  assert.deepEqual(order, ["onSnapshot", "onStatus", "onEvent", "startEvents"]);
});

test("startHubBridgeEvents falls back to connection.get() when remoteClient is absent", async () => {
  const conn: ConnectionState = { activeHostId: "h1", hosts: [], clientName: "c1" };
  let seen: ConnectionState | undefined;
  const bridge = {
    request: async () => ({ status: 200, body: "" }),
    startEvents() {},
    onEvent: () => () => {},
    onStatus: () => () => {},
    connection: {
      get: async () => conn,
      onState: () => () => {},
    },
  } as unknown as CrossAgentsBridge;

  startHubBridgeEvents(
    {
      onSnapshot() {},
      onConnection: (c) => { seen = c; },
      onStatus() {},
      onEvent() {},
    },
    bridge,
  );
  await Promise.resolve();
  assert.equal(seen, conn);
});
