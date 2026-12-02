import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applySlotInfoBody,
  captureSnapshotSeq,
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

  setResponse(path: string, body: unknown, status = 200) {
    this.responses.set(path, { status, body: JSON.stringify(body) });
  }

  setError(path: string, err: Error) {
    this.responses.set(path, err);
  }

  async request(_method: HttpMethod, path: string): Promise<HttpReply> {
    this.requestedPaths.push(path);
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

test("slotToHostSummary cleans hostname, prefers alias, and maps link path/rtt", () => {
  const slot = createSlot(makeRecord({ alias: "实验室 Mac" }));
  slot.phase = "connected";
  slot.detail = "";
  slot.os = "macos";
  slot.waitingCount = 2;
  slot.runningCount = 3;
  slot.linkStatus = {
    kind: "p2p",
    p2pState: "active",
    p2pInfo: {
      rttMs: 14,
      localType: "host",
      remoteType: "srflx",
      ipFamily: "IPv4",
      hubCandidates: [],
      connectedAt: 1000,
    },
  };

  const summary = slotToHostSummary(slot);
  assert.equal(summary.id, "host-a");
  assert.equal(summary.name, "实验室 Mac");
  assert.equal(summary.rawHost, "workstation.local");
  assert.equal(summary.os, "macos");
  assert.equal(summary.status, "connected");
  assert.equal(summary.path, "direct");
  assert.equal(summary.rttMs, 14);
  assert.equal(summary.waitingCount, 2);
  assert.equal(summary.runningCount, 3);
});

test("refreshSlotHubStatus consumes only GET /v1/info summary and never fans out to legacy endpoints", async () => {
  const slot = createSlot(makeRecord());
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", {
    machine: { os: "macos", hostname: "workstation.local" },
    summary: { waiting_count: 0, running_count: 3 },
  });

  let changedCalls = 0;
  await refreshSlotHubStatus(slot, transport, {
    isCurrent: () => true,
    persist: () => {},
    onChange: () => { changedCalls += 1; },
    onUnauthorized: () => { assert.fail("should not be unauthorized"); },
  });

  assert.deepEqual(transport.requestedPaths, ["/v1/info"]);
  assert.equal(slot.waitingCount, 0);
  assert.equal(slot.runningCount, 3);
  assert.equal(changedCalls, 1);
});

test("refreshSlotHubStatus defaults counts to 0 when /v1/info omits summary without legacy fallback requests", async () => {
  const slot = createSlot(makeRecord());
  slot.waitingCount = 5;
  slot.runningCount = 2;
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", { machine: { os: "linux", hostname: "gpu-box.lan" } });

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
  });

  assert.deepEqual(transport.requestedPaths, ["/v1/info"]);
  assert.equal(slot.os, "linux");
  assert.deepEqual(persisted, [{ host: "gpu-box.lan" }]);
  assert.equal(slot.waitingCount, 0);
  assert.equal(slot.runningCount, 0);
  assert.equal(changedCalls, 1);
});

test("refreshSlotHubStatus and refreshSlotPairingMeta propagate 401 and TransportError(unauthorized) immediately", async () => {
  // 1) /v1/info rejects with TransportError("unauthorized")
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
    });
    assert.deepEqual(reasons, ["token revoked"]);
  }

  // 2) /v1/info returns HTTP 401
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
    });
    assert.equal(reasons.length, 1);
  }

  // 3) refreshSlotPairingMeta /v1/devices rejects with TransportError("unauthorized")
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
    });
    assert.deepEqual(reasons, ["device revoked"]);
  }

  // 4) refreshSlotPairingMeta /v1/link returns HTTP 401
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
    });
    assert.equal(reasons.length, 1);
  }
});

test("captureSnapshotSeq and applySlotInfoBody update seq, summary, hostname, and clearAlias", () => {
  const slot = createSlot(makeRecord({ alias: "旧别名" }));
  captureSnapshotSeq(slot, JSON.stringify({ last_seq: 17 }));
  captureSnapshotSeq(slot, JSON.stringify({ last_seq: 9 }));
  assert.equal(slot.snapshotSeq, 17);

  const patches: Array<Partial<PairingRecord>> = [];
  const changed = applySlotInfoBody(
    slot,
    JSON.stringify({
      machine: { os: "macos", hostname: "MacBook-Air.local" },
      summary: { waiting_count: 1, running_count: 2 },
    }),
    (p) => patches.push(p),
    { clearAlias: true },
  );
  assert.equal(slot.os, "macos");
  assert.equal(slot.waitingCount, 1);
  assert.equal(slot.runningCount, 2);
  assert.deepEqual(patches, [{ host: "MacBook-Air.local", alias: "" }]);
  assert.equal(changed, false);
});
