import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applySlotInfoBody,
  captureSnapshotSeq,
  createSlot,
  refreshSlotHubStatus,
  slotToHostSummary,
  toTunnelState,
} from "./hubSlot.ts";
import type { EventHandle, HttpMethod, HttpReply, HubTransport } from "./transport/index.ts";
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
  private responses = new Map<string, HttpReply>();

  setResponse(path: string, body: unknown, status = 200) {
    this.responses.set(path, { status, body: JSON.stringify(body) });
  }

  async request(_method: HttpMethod, path: string): Promise<HttpReply> {
    return this.responses.get(path) ?? { status: 404, body: "{}" };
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

test("refreshSlotHubStatus computes waitingCount and runningCount without double-counting approvals", async () => {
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
      // r1 already has open approval HumanItem q3 -> must not double count
      { id: "r1", status: "awaiting_approval", config: { auto_approve: false, policy: { plan_approval: "required" } } },
      // r2 awaits plan approval without HumanItem -> counts +1 waiting
      { id: "r2", status: "awaiting_approval", config: { auto_approve: false, policy: { plan_approval: "required" } } },
      // r3 completed and unlanded -> counts +1 waiting
      { id: "r3", status: "completed", landed: null, in_place: false, nothing_to_land: false },
      // r4 running -> counts toward runningCount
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
    onChange: () => {
      changedCalls += 1;
    },
  });

  assert.equal(slot.os, "linux");
  assert.deepEqual(persisted, [{ host: "gpu-box.lan" }]);
  // q1 + q3 + r2 + r3 = 4
  assert.equal(slot.waitingCount, 4);
  // max(2 active agents, 1 running run) = 2
  assert.equal(slot.runningCount, 2);
  assert.equal(changedCalls, 1);
});

test("captureSnapshotSeq and applySlotInfoBody update seq and machine metadata", () => {
  const slot = createSlot(makeRecord());
  captureSnapshotSeq(slot, JSON.stringify({ last_seq: 17 }));
  captureSnapshotSeq(slot, JSON.stringify({ last_seq: 9 }));
  assert.equal(slot.snapshotSeq, 17);

  const patches: Array<Partial<PairingRecord>> = [];
  const changed = applySlotInfoBody(
    slot,
    JSON.stringify({ machine: { os: "macos", hostname: "MacBook-Air.local" } }),
    (p) => patches.push(p),
  );
  assert.equal(slot.os, "macos");
  assert.deepEqual(patches, [{ host: "MacBook-Air.local" }]);
  assert.equal(changed, false);
});
