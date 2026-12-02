import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { connectionPill } from "./connection.ts";

function makeRemoteHost(overrides: Partial<HostSummary> = {}): HostSummary {
  return {
    id: "h-remote",
    kind: "remote",
    name: "centre.example",
    rawHost: "centre.example",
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

function makeLocalHost(overrides: Partial<HostSummary> = {}): HostSummary {
  return {
    id: "local",
    kind: "local",
    name: "MacBook-Pro.local",
    rawHost: "MacBook-Pro.local",
    status: "connected",
    path: "local",
    waitingCount: 0,
    runningCount: 0,
    ...overrides,
  };
}

test("connectionPill reports local, missing bundledHub, and offline local hosts accurately", () => {
  assert.deepEqual(connectionPill(undefined, undefined), {
    label: "本机",
    tone: "ok",
    title: "已连接本机；点击查看连接设置",
  });

  const noHub: ConnectionState = {
    bundledHub: false,
    activeHostId: "local",
    hosts: [makeLocalHost({ status: "offline" })],
    defaultDeviceName: "pc-gui",
  };
  assert.equal(connectionPill(noHub, undefined).label, "离线");
  assert.equal(connectionPill(noHub, undefined).tone, "danger");

  const localOnline: ConnectionState = {
    bundledHub: true,
    activeHostId: "local",
    hosts: [makeLocalHost()],
    defaultDeviceName: "MacBook-Pro",
  };
  const pill = connectionPill(localOnline, undefined);
  assert.equal(pill.label, "本机");
  assert.equal(pill.tone, "ok");
  assert.match(pill.title, /MacBook-Pro/);
});

test("connectionPill maps remote host states and paths purely from activeHostId + hosts", () => {
  const baseState = (remoteHost: HostSummary): ConnectionState => ({
    bundledHub: true,
    activeHostId: remoteHost.id,
    hosts: [makeLocalHost(), remoteHost],
    defaultDeviceName: "pc-gui",
  });

  const p2p = connectionPill(baseState(makeRemoteHost({ status: "connected", path: "direct", via: "link" })), undefined);
  assert.deepEqual([p2p.label, p2p.tone], ["P2P 直连", "ok"]);

  const directHttps = connectionPill(baseState(makeRemoteHost({ status: "connected", path: "direct", via: "direct" })), undefined);
  assert.deepEqual([directHttps.label, directHttps.tone], ["HTTPS 直连", "ok"]);

  const relay = connectionPill(baseState(makeRemoteHost({ status: "connected", path: "relay", alias: "训练机" })), undefined);
  assert.deepEqual([relay.label, relay.tone], ["经中继", "warn"]);
  assert.match(relay.title, /远程 训练机/);

  const connecting = connectionPill(baseState(makeRemoteHost({ status: "connecting", reason: "正在打洞" })), undefined);
  assert.deepEqual([connecting.label, connecting.tone], ["连接中", "warn"]);
  assert.match(connecting.title, /正在打洞/);

  const offline = connectionPill(baseState(makeRemoteHost({ status: "offline", reason: "隧道断开了" })), undefined);
  assert.deepEqual([offline.label, offline.tone], ["离线", "danger"]);
  assert.match(offline.title, /隧道断开了/);

  const revoked = connectionPill(baseState(makeRemoteHost({ status: "revoked", reason: "已被吊销", stopped: true })), undefined);
  assert.deepEqual([revoked.label, revoked.tone], ["已吊销", "danger"]);
  assert.match(revoked.title, /已被吊销/);
});

test("connectionPill resolves mobile RemoteClientSnapshot activeHostId, aliases, and phases", () => {
  const hosts: HostSummary[] = [
    makeLocalHost(),
    makeRemoteHost({
      id: "h-gpu",
      name: "gpu-box.local",
      rawHost: "gpu-box.local",
      alias: "训练机",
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
  assert.match(mobilePill.title, /远程 训练机/);

  const revokedPill = connectionPill(undefined, { ...mobileSnap, phase: "revoked", detail: "已吊销" });
  assert.equal(revokedPill.label, "已吊销");
  assert.equal(revokedPill.tone, "danger");
});
