import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot, TunnelState } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { connectionPill, connectionWords, markWords, targetWords, tunnelWords } from "./connection.ts";

const target = { host: "centre.example" };

test("a local package without a hub shows a warning in both places", () => {
  const state: ConnectionState = { mode: "local", bundledHub: false, defaultDeviceName: "pc-gui" };
  assert.deepEqual(connectionWords(state), { mode: "local", label: "本机", status: "不带 hub", tone: "danger" });
  assert.deepEqual(markWords(state), {
    text: "本机 · 不带 hub",
    tone: "danger",
    title: "这个安装包不带 hub：在 设置 →「连接」 里连另一台电脑上的 hub",
  });
});

test("a target reads as host", () => {
  assert.equal(targetWords({ host: "centre" }), "centre");
  assert.equal(targetWords(target), "centre.example");
});

test("the tunnel says 连接中 / 已连接 / 未连接 with the reason", () => {
  assert.deepEqual(tunnelWords(undefined), { word: "未连接", detail: "还没有隧道", tone: "muted" });
  assert.deepEqual(tunnelWords({ status: "connecting" }), { word: "连接中", tone: "warn" });

  const up = tunnelWords({ status: "connected", localPort: 50123, path: "direct" });
  assert.equal(up.word, "已连接");
  assert.equal(up.detail, undefined);
  assert.equal(up.tone, "ok");

  const down = tunnelWords({ status: "offline", reason: "隧道已断开", localPort: 50123 });
  assert.equal(down.word, "未连接");
  assert.equal(down.detail, "隧道已断开");
  assert.equal(down.tone, "danger");

  // A stop is final: say so, or the person waits for a retry that never comes.
  const stopped = tunnelWords({ status: "offline", reason: "这台设备已被吊销或 token 失效，请重新配对", stopped: true } satisfies TunnelState);
  assert.equal(stopped.detail, "这台设备已被吊销或 token 失效，请重新配对；不会再自动重连");
});

test("local mode is 本机; remote mode carries the target and the tunnel's state", () => {
  assert.deepEqual(connectionWords(undefined), { mode: "local", label: "本机", status: "本机的 hub", tone: "ok" });
  const local: ConnectionState = { mode: "local", bundledHub: true, defaultDeviceName: "pc-gui" };
  assert.equal(connectionWords(local).label, "本机");

  const remote: ConnectionState = {
    mode: "remote",
    bundledHub: true,
    remote: { target, via: "link", deviceName: "mac-gui", deviceId: "d1", pairedAt: "2026-11-08T10:00:00Z" },
    tunnel: { status: "connected", localPort: 50123, path: "relay" },
    defaultDeviceName: "pc-gui",
  };
  assert.deepEqual(connectionWords(remote), {
    mode: "remote",
    label: "远程 centre.example",
    status: "已连接",
    detail: undefined,
    tone: "ok",
  });

  const direct: ConnectionState = {
    mode: "remote",
    bundledHub: false,
    remote: { target, via: "direct", deviceName: "iphone", deviceId: "d2", pairedAt: "2026-11-08T10:00:00Z" },
    tunnel: { status: "connected" },
    defaultDeviceName: "iphone",
  };
  assert.equal(connectionWords(direct).status, "已连接");
});

test("the sidebar mark is red whenever the remote tunnel is not up", () => {
  assert.deepEqual(markWords(undefined), {
    text: "本机",
    tone: "ok",
    title: "这个窗口连的是本机的 hub；在设置 →「连接」里可以连到其他主机",
  });
  const base: ConnectionState = {
    mode: "remote",
    bundledHub: true,
    remote: { target, via: "link", deviceName: "mac-gui", deviceId: "d1", pairedAt: "2026-11-08T10:00:00Z" },
    defaultDeviceName: "pc-gui",
  };
  const up = markWords({ ...base, tunnel: { status: "connected", localPort: 50123, path: "direct" } });
  assert.equal(up.text, "远程 centre.example");
  assert.equal(up.tone, "ok");
  // A pairing saved but not started yet is still not connected, and reads red.
  const noTunnel = markWords(base);
  assert.equal(noTunnel.text, "远程 centre.example · 未连接");
  assert.equal(noTunnel.tone, "danger");
  // Connecting is not connected: the person should see the difference.
  assert.equal(markWords({ ...base, tunnel: { status: "connecting" } }).text, "远程 centre.example · 连接中");
  const down = markWords({ ...base, tunnel: { status: "offline", reason: "隧道断开了" } });
  assert.equal(down.text, "远程 centre.example · 未连接");
  assert.equal(down.tone, "danger");
  assert.match(down.title, /隧道断开了/);
});

test("connectionPill resolves activeHostId and HostSummary aliases on desktop and mobile", () => {
  const hosts: HostSummary[] = [
    {
      id: "local",
      kind: "local",
      name: "MacBook-Pro.local",
      rawHost: "MacBook-Pro.local",
      status: "connected",
      path: "local",
      waitingCount: 0,
      runningCount: 0,
    },
    {
      id: "h-gpu",
      kind: "remote",
      name: "gpu-box.local",
      rawHost: "gpu-box.local",
      alias: "训练机",
      status: "connected",
      path: "relay",
      via: "link",
      waitingCount: 2,
      runningCount: 1,
    },
  ];
  const localPill = connectionPill({
    mode: "local",
    bundledHub: true,
    activeHostId: "local",
    hosts,
    defaultDeviceName: "MacBook-Pro",
  }, undefined);
  assert.equal(localPill.label, "本机");
  assert.match(localPill.title, /MacBook-Pro/);

  const remotePill = connectionPill({
    mode: "remote",
    bundledHub: true,
    activeHostId: "h-gpu",
    hosts,
    defaultDeviceName: "MacBook-Pro",
  }, undefined);
  assert.equal(remotePill.label, "经中继");
  assert.equal(remotePill.tone, "warn");
  assert.match(remotePill.title, /远程 训练机/);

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
