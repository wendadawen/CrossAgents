import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applySlotInfoBody,
  createSlot,
  refreshSlotHubStatus,
  refreshSlotPairingMeta,
  slotToHostSummary,
} from "./hubSlot.ts";
import { TransportError, type EventHandle, type HttpMethod, type HttpReply, type HubTransport } from "./transportContract.ts";
import type { PairingRecord } from "./types.ts";

function makeRecord(overrides: Partial<PairingRecord> = {}): PairingRecord {
  return {
    id: "host-a",
    hubId: "hub-a",
    mode: "iroh",
    endpoint: "ep-a",
    host: "workstation.local",
    deviceId: "dev-a",
    deviceName: "My iPhone",
    token: "cad_tok",
    pairedAt: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

class FakeTransport implements HubTransport {
  readonly mode = "iroh" as const;
  private responses = new Map<string, HttpReply | Error>();
  requestedPaths: string[] = [];
  postedBodies: Array<{ path: string; body: unknown }> = [];

  setResponse(path: string, body: unknown, status = 200) {
    this.responses.set(path, { status, body: JSON.stringify(body) });
  }

  setError(path: string, err: Error) {
    this.responses.set(path, err);
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    this.requestedPaths.push(path);
    if (method === "POST") this.postedBodies.push({ path, body });
    const entry = this.responses.get(path);
    if (entry instanceof Error) throw entry;
    return entry ?? { status: 404, body: "{}" };
  }

  async subscribeEvents(): Promise<EventHandle> {
    return { cancel: () => {} };
  }

  isClosed(): boolean {
    return false;
  }

  async close(): Promise<void> {}
}

test("slotToHostSummary cleans canonical hostname, exposes hubId and via, and maps link path", () => {
  const slot = createSlot(makeRecord({ host: "workstation.local", hubId: "hub-uuid-1" }));
  slot.phase = "connected";
  slot.detail = "";
  slot.os = "macos";
  slot.waitingCount = 2;
  slot.runningCount = 3;
  slot.linkStatus = {
    kind: "p2p",
    p2pState: "active",
  };

  const summary = slotToHostSummary(slot);
  assert.equal(summary.id, "host-a");
  assert.equal(summary.hubId, "hub-uuid-1");
  assert.equal(summary.name, "workstation");
  assert.equal(summary.rawHost, "workstation.local");
  assert.equal(summary.os, "macos");
  assert.equal(summary.status, "connected");
  assert.equal(summary.path, "direct");
  assert.equal(summary.via, "link");
  assert.equal(summary.waitingCount, 2);
  assert.equal(summary.runningCount, 3);
  assert.equal("alias" in summary, false);
  assert.equal("kind" in summary, false);
});

test("refreshSlotHubStatus consumes only GET /v1/info summary and never fans out to legacy endpoints", async () => {
  const slot = createSlot(makeRecord());
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", {
    hub_id: "hub-a",
    machine: { os: "macos", hostname: "workstation.local" },
    summary: { waiting_count: 0, running_count: 3 },
  });

  let changedCalls = 0;
  await refreshSlotHubStatus(slot, transport, {
    isCurrent: () => true,
    persist: () => {},
    onChange: () => { changedCalls += 1; },
    onUnauthorized: () => { assert.fail("should not be unauthorized"); },
    onTransportFailure: () => { assert.fail("unexpected transport failure"); },
  });

  assert.deepEqual(transport.requestedPaths, ["/v1/info"]);
  assert.equal(slot.waitingCount, 0);
  assert.equal(slot.runningCount, 3);
  assert.equal(changedCalls, 1);
});

test("refreshSlotHubStatus defaults counts to 0 when /v1/info omits summary without legacy fallback requests", async () => {
  const slot = createSlot(makeRecord({ hubId: undefined }));
  slot.waitingCount = 5;
  slot.runningCount = 2;
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", {
    hub_id: "hub-discovered",
    machine: { os: "linux", hostname: "gpu-box.lan" },
  });

  const persisted: Array<Partial<PairingRecord>> = [];
  let changedCalls = 0;

  await refreshSlotHubStatus(slot, transport, {
    isCurrent: () => true,
    persist: (patch) => {
      persisted.push(patch);
      slot.record = { ...slot.record, ...patch };
    },
    onChange: () => { changedCalls += 1; },
    onUnauthorized: () => { assert.fail("should not be unauthorized"); },
    onTransportFailure: () => { assert.fail("unexpected transport failure"); },
  });

  assert.deepEqual(transport.requestedPaths, ["/v1/info"]);
  assert.equal(slot.os, "linux");
  assert.deepEqual(persisted, [{ host: "gpu-box.lan", hubId: "hub-discovered" }]);
  assert.equal(slot.waitingCount, 0);
  assert.equal(slot.runningCount, 0);
  assert.equal(changedCalls, 1);
});

test("refreshSlotPairingMeta auto-syncs clientName via POST /v1/devices/self/name when drifted", async () => {
  const slot = createSlot(makeRecord({ deviceName: "Old Name" }));
  const transport = new FakeTransport();
  transport.setResponse("/v1/devices", { devices: [{ id: "dev-a", name: "Old Name", level: "write" }] });
  transport.setResponse("/v1/devices/self/name", { id: "dev-a", name: "主力手机", level: "write" });
  transport.setResponse("/v1/link", { relay_url: "https://relay.example.com/", addrs: [] });

  const persisted: Array<Partial<PairingRecord>> = [];
  await refreshSlotPairingMeta(
    slot,
    transport,
    {
      isCurrent: () => true,
      persist: (patch) => {
        persisted.push(patch);
        slot.record = { ...slot.record, ...patch };
      },
      onChange: () => {},
      onUnauthorized: () => { assert.fail("should not be unauthorized"); },
      onTransportFailure: () => { assert.fail("unexpected transport failure"); },
    },
    "主力手机",
  );

  assert.deepEqual(transport.postedBodies, [{ path: "/v1/devices/self/name", body: { name: "主力手机" } }]);
  assert.equal(slot.record.deviceName, "主力手机");
  assert.ok(persisted.some((p) => p.deviceName === "主力手机"));
});

test("refreshSlotHubStatus and refreshSlotPairingMeta propagate 401 and TransportError(unauthorized) immediately", async () => {
  {
    const slot = createSlot(makeRecord());
    const transport = new FakeTransport();
    transport.setError("/v1/info", new TransportError("unauthorized", "token revoked", 401));
    const reasons: string[] = [];
    await refreshSlotHubStatus(slot, transport, {
      isCurrent: () => true,
      persist: () => {},
      onChange: () => {},
      onUnauthorized: (r) => reasons.push(r),
      onTransportFailure: () => { assert.fail("unexpected transport failure"); },
    });
    assert.deepEqual(reasons, ["token revoked"]);
  }

  {
    const slot = createSlot(makeRecord());
    const transport = new FakeTransport();
    transport.setResponse("/v1/info", { error: { code: "unauthorized" } }, 401);
    const reasons: string[] = [];
    await refreshSlotHubStatus(slot, transport, {
      isCurrent: () => true,
      persist: () => {},
      onChange: () => {},
      onUnauthorized: (r) => reasons.push(r),
      onTransportFailure: () => { assert.fail("unexpected transport failure"); },
    });
    assert.equal(reasons.length, 1);
  }

  {
    const slot = createSlot(makeRecord());
    const transport = new FakeTransport();
    transport.setError("/v1/devices", new TransportError("unauthorized", "device revoked", 401));
    const reasons: string[] = [];
    await refreshSlotPairingMeta(slot, transport, {
      isCurrent: () => true,
      persist: () => {},
      onChange: () => {},
      onUnauthorized: (r) => reasons.push(r),
      onTransportFailure: () => { assert.fail("unexpected transport failure"); },
    });
    assert.deepEqual(reasons, ["device revoked"]);
  }

  {
    const slot = createSlot(makeRecord());
    const transport = new FakeTransport();
    transport.setResponse("/v1/devices", { devices: [] });
    transport.setResponse("/v1/link", {}, 401);
    const reasons: string[] = [];
    await refreshSlotPairingMeta(slot, transport, {
      isCurrent: () => true,
      persist: () => {},
      onChange: () => {},
      onUnauthorized: (r) => reasons.push(r),
      onTransportFailure: () => { assert.fail("unexpected transport failure"); },
    });
    assert.equal(reasons.length, 1);
  }
});

test("applySlotInfoBody updates summary, hub_id, and hostname without poisoning SSE cursor", () => {
  const slot = createSlot(makeRecord({ hubId: undefined }));
  const patches: Array<Partial<PairingRecord>> = [];
  const changed = applySlotInfoBody(
    slot,
    JSON.stringify({
      hub_id: "hub-uuid-99",
      machine: { os: "macos", hostname: "MacBook-Air.local" },
      summary: { waiting_count: 1, running_count: 2 },
    }),
    (p) => patches.push(p),
  );
  assert.equal(slot.os, "macos");
  assert.equal(slot.waitingCount, 1);
  assert.equal(slot.runningCount, 2);
  assert.deepEqual(patches, [{ host: "MacBook-Air.local", hubId: "hub-uuid-99" }]);
  assert.equal(changed, false);
});


test("refreshSlotHubStatus reports a current HTTP failure and ignores a stale response", async () => {
  const slot = createSlot(makeRecord());
  const transport = new FakeTransport();
  const failures: unknown[] = [];
  let current = true;
  const cb = {
    isCurrent: () => current,
    persist: () => {},
    onChange: () => {},
    onUnauthorized: () => { assert.fail("unexpected revocation"); },
    onTransportFailure: (error: unknown) => failures.push(error),
  };
  transport.setError("/v1/info", new TransportError("transport", "request timed out"));
  await refreshSlotHubStatus(slot, transport, cb);
  assert.equal(failures.length, 1);
  current = false;
  await refreshSlotHubStatus(slot, transport, cb);
  assert.equal(failures.length, 1);
});
