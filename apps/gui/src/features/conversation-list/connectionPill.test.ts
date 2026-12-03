import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../../bridge";
import type { HostSummary } from "../../state/hostTypes";
import { connectionPill } from "../../lib/connection.ts";

function makeDesktopState(overrides: Partial<HostSummary>): ConnectionState {
  const host: HostSummary = {
    id: "d1",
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
  return {
    activeHostId: host.id,
    hosts: [host],
    clientName: "pc-gui",
  };
}

test("connectionPill covers unpaired, direct, P2P 直连, 经中继, 连接中 and 离线 across desktop and mobile", () => {
  assert.equal(connectionPill(undefined, undefined).label, "未连接");
  assert.equal(
    connectionPill(
      {
        activeHostId: "h1",
        hosts: [{ id: "h1", name: "pc", rawHost: "pc", status: "connected", path: "direct", via: "direct", waitingCount: 0, runningCount: 0 }],
        clientName: "pc",
      },
      undefined,
    ).label,
    "直连",
  );
  assert.equal(
    connectionPill(
      {
        activeHostId: "h1",
        hosts: [{ id: "h1", name: "pc", rawHost: "pc", status: "offline", via: "direct", waitingCount: 0, runningCount: 0 }],
        clientName: "pc",
      },
      undefined,
    ).label,
    "离线",
  );

  const tauriP2p = connectionPill(makeDesktopState({ status: "connected", path: "direct", via: "link" }), undefined);
  assert.deepEqual([tauriP2p.label, tauriP2p.tone], ["P2P 直连", "ok"]);

  const tauriRelay = connectionPill(makeDesktopState({ status: "connected", path: "relay", via: "link" }), undefined);
  assert.deepEqual([tauriRelay.label, tauriRelay.tone], ["经中继", "warn"]);

  const tauriConnecting = connectionPill(makeDesktopState({ status: "connecting", reason: "正在打洞" }), undefined);
  assert.deepEqual([tauriConnecting.label, tauriConnecting.tone], ["连接中", "warn"]);
  assert.match(tauriConnecting.title, /正在打洞/);

  const tauriOffline = connectionPill(makeDesktopState({ status: "offline", reason: "已断开" }), undefined);
  assert.deepEqual([tauriOffline.label, tauriOffline.tone], ["离线", "danger"]);

  const baseSnap: RemoteClientSnapshot = {
    platform: "android",
    phase: "connecting",
    detail: "正在通过原生 QUIC 连接 Hub…",
    pairing: { mode: "iroh", host: "dev-mac", deviceId: "d1", deviceName: "phone", token: "t", pairedAt: "2026-11-08T10:00:00Z" },
  };
  const mobileConnecting = connectionPill(undefined, baseSnap);
  assert.equal(mobileConnecting.label, "连接中");
  assert.equal(mobileConnecting.title, "正在通过原生 QUIC 连接 Hub…");

  const mobileP2p = connectionPill(undefined, {
    ...baseSnap,
    phase: "connected",
    linkStatus: { kind: "p2p", p2pState: "active" },
  });
  assert.deepEqual([mobileP2p.label, mobileP2p.tone], ["P2P 直连", "ok"]);

  const mobileRelay = connectionPill(undefined, {
    ...baseSnap,
    phase: "connected",
    linkStatus: { kind: "relay", p2pState: "fallback", p2pNote: "UDP blocked" },
  });
  assert.deepEqual([mobileRelay.label, mobileRelay.tone], ["经中继", "warn"]);
  assert.match(mobileRelay.title, /UDP blocked/);

  assert.equal(connectionPill(undefined, { ...baseSnap, phase: "revoked", detail: "已吊销" }).tone, "danger");
});
