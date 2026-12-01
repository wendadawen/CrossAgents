import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applySlotInfoBody,
  captureSnapshotSeq,
  createSlot,
  refreshSlotHubStatus,
  refreshSlotPairingMeta,
  slotToHostSummary,
  toTunnelState,
} from "./hubSlot.ts";
import { TransportError, type EventHandle, type HttpMethod, type HttpReply, type HubTransport } from "./transport/types.ts";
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

test("toTunnelState maps phases to tunnel states accurately", () => {
  const rec = makeRecord();
  assert.equal(toTunnelState("connecting", "dialing", null), undefined);
  assert.deepEqual(toTunnelState("connecting", "dialing", rec), { status: "connecting", reason: "dialing" });
  assert.deepEqual(toTunnelState("revoked", "bad token", rec), { status: "offline", reason: "bad token", stopped: true });
  assert.deepEqual(toTunnelState("connected", "", rec, { kind: "relay", p2pState: "fallback" }), {
    status: "connected",
    path: "relay",
  });
});

test("refreshSlotHubStatus prefers authoritative HubInfo.summary and skips legacy fan-out requests", async () => {
  const slot = createSlot(makeRecord());
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", {
    machine: { os: "macos", hostname: "workstation.local" },
    summary: { waiting_count: 0, running_count: 3 },
  });
  // Legacy endpoints intentionally hold conflicting numbers that MUST NOT be queried or applied
  transport.setResponse("/v1/questions", {
    items: [{ id: "q1", status: "open", kind: "question" }],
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

test("refreshSlotHubStatus fallback excludes notice items and avoids double-counting approvals", async () => {
  const slot = createSlot(makeRecord());
  const transport = new FakeTransport();
  transport.setResponse("/v1/info", { machine: { os: "linux", hostname: "gpu-box.lan" } });
  transport.setResponse("/v1/questions", {
    items: [
      { id: "q1", status: "open", kind: "question", action: null, run_id: null, task_id: null },
      { id: "q2", status: "open", kind: "notice", action: null, run_id: null, task_id: null },
      { id: "q3", status: "open", kind: "approval", action: "approval", run_id: "r1", task_id: null },
      { id: "q4", status: "answered", kind: "question", action: null, run_id: null, task_id: null },
    ],
  });
  transport.setResponse("/v1/runs", {
    runs: [
      { id: "r1", status: "awaiting_approval", config: { auto_approve: false, policy: { plan_approval: "required" } } },
      { id: "r2", status: "awaiting_approval", config: { auto_approve: false, policy: { plan_approval: "required" } } },
      { id: "r3", status: "completed", landed: null, in_place: false, nothing_to_land: false },
      { id: "r4", status: "running" },
    ],
  });
  transport.setResponse("/v1/agents", {
    agents: [
      { id: "a1", status: "running", archived_at: null },
      { id: "a2", status: "starting", archived_at: null },
      { id: "a3", status: "running", archived_at: "2026-12-01T00:00:00Z" },
      { id: "a4", status: "idle", archived_at: null },
    ],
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
  });

  assert.equal(slot.os, "linux");
  assert.deepEqual(persisted, [{ host: "gpu-box.lan" }]);
  assert.equal(slot.waitingCount, 4);
  assert.equal(slot.runningCount, 2);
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

  // 2) Fallback /v1/questions returns HTTP 401
  {
    const slot = createSlot(makeRecord());
    const transport = new FakeTransport();
    transport.setResponse("/v1/info", { machine: { os: "macos", hostname: "workstation.local" } });
    transport.setResponse("/v1/questions", { error: { code: "unauthorized" } }, 401);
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
