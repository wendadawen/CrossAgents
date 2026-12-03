import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../state/hostTypes";
import { connectionPill } from "./connection.ts";

function makeHost(overrides: Partial<HostSummary> = {}): HostSummary {
  return {
    id: "h-1",
    hubId: "hub-1",
    name: "workstation.example",
    rawHost: "workstation.example",
    status: "connected",
    path: "direct",
    via: "link",
    deviceName: "mac-gui",
    deviceId: "d1",
    pairedAt: "2026-11-08T10:00:00Z",
    waitingCount: 0,
    runningCount: 0,
    ...overrides,
  };
}

test("connectionPill reports unpaired/empty states without local fallback", () => {
  assert.deepEqual(connectionPill(undefined, undefined), {
    label: "未连接",
    tone: "muted",
    title: "尚未连接 Hub；点击前往连接设置",
  });

  const emptyState: ConnectionState = {
    activeHostId: "",
    hosts: [],
    clientName: "pc-gui",
  };
  assert.equal(connectionPill(emptyState, undefined).label, "未连接");
  assert.equal(connectionPill(emptyState, undefined).tone, "muted");
});

test("connectionPill maps uniform host states and paths purely from activeHostId + hosts", () => {
  const baseState = (host: HostSummary): ConnectionState => ({
    activeHostId: host.id,
    hosts: [host],
    clientName: "pc-gui",
  });

  const p2p = connectionPill(baseState(makeHost({ status: "connected", path: "direct", via: "link" })), undefined);
  assert.deepEqual([p2p.label, p2p.tone], ["P2P 直连", "ok"]);

  const direct = connectionPill(baseState(makeHost({ status: "connected", path: "direct", via: "direct" })), undefined);
  assert.deepEqual([direct.label, direct.tone], ["直连", "ok"]);

  const relay = connectionPill(baseState(makeHost({ status: "connected", path: "relay", rawHost: "训练机.local" })), undefined);
  assert.deepEqual([relay.label, relay.tone], ["经中继", "warn"]);
  assert.match(relay.title, /训练机/);

  const connecting = connectionPill(baseState(makeHost({ status: "connecting", reason: "正在打洞" })), undefined);
  assert.deepEqual([connecting.label, connecting.tone], ["连接中", "warn"]);
  assert.match(connecting.title, /正在打洞/);

  const offline = connectionPill(baseState(makeHost({ status: "offline", reason: "隧道断开了" })), undefined);
  assert.deepEqual([offline.label, offline.tone], ["离线", "danger"]);
  assert.match(offline.title, /隧道断开了/);

  const revoked = connectionPill(baseState(makeHost({ status: "revoked", reason: "已被吊销", stopped: true })), undefined);
  assert.deepEqual([revoked.label, revoked.tone], ["已吊销", "danger"]);
  assert.match(revoked.title, /已被吊销/);
});

test("connectionPill resolves mobile RemoteClientSnapshot activeHostId and phases cleanly", () => {
  const hosts: HostSummary[] = [
    makeHost({
      id: "h-gpu",
      name: "gpu-box",
      rawHost: "gpu-box.local",
      status: "connected",
      path: "relay",
      waitingCount: 2,
      runningCount: 1,
    }),
  ];

  const mobileSnap: RemoteClientSnapshot = {
    platform: "android",
    phase: "connected",
    detail: "",
    activeHostId: "h-gpu",
    hosts,
    pairing: null,
    linkStatus: { kind: "p2p", p2pState: "active" },
  };
  const mobilePill = connectionPill(undefined, mobileSnap);
  assert.equal(mobilePill.label, "经中继");
  assert.match(mobilePill.title, /gpu-box/);

  const revokedPill = connectionPill(undefined, { ...mobileSnap, phase: "revoked", detail: "已吊销" });
  assert.equal(revokedPill.label, "已吊销");
  assert.equal(revokedPill.tone, "danger");

  const unpairedPill = connectionPill(undefined, { ...mobileSnap, phase: "unpaired", hosts: [], activeHostId: "" });
  assert.equal(unpairedPill.label, "未连接");
  assert.equal(unpairedPill.tone, "muted");
});
