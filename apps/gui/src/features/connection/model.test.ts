import assert from "node:assert/strict";
import { test } from "node:test";
import type { RemoteClientSnapshot } from "../../bridge";
import type { HostSummary } from "../../hostTypes";
import {
  canReconnectHost,
  hostActionErrorText,
  hostSecondaryText,
  hostStatusBadge,
  inviteExpiryState,
  p2pDiagView,
  relayHostLabel,
  toneChipClass,
} from "./model.ts";

function host(overrides: Partial<HostSummary> = {}): HostSummary {
  return {
    id: "h-1",
    kind: "remote",
    name: "Mac-Mini",
    rawHost: "Mac-Mini.local",
    status: "connected",
    path: "direct",
    waitingCount: 0,
    runningCount: 0,
    ...overrides,
  };
}

test("hostStatusBadge maps local and remote host states cleanly", () => {
  assert.deepEqual(hostStatusBadge(host({ id: "local", kind: "local", status: "connected" })), {
    label: "本机",
    toneClass: "",
  });
  assert.deepEqual(hostStatusBadge(host({ id: "local", kind: "local", status: "offline" })), {
    label: "离线",
    toneClass: "danger",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "connected", path: "direct" })), {
    label: "P2P 直连",
    toneClass: "ok",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "connected", path: "relay" })), {
    label: "中继在线",
    toneClass: "warn",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "connecting" })), {
    label: "连接中",
    toneClass: "warn",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "offline" })), {
    label: "离线",
    toneClass: "danger",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "revoked" })), {
    label: "授权已吊销",
    toneClass: "danger",
  });
});

test("hostSecondaryText and canReconnectHost derive concise factual metadata", () => {
  assert.equal(hostSecondaryText(host({ status: "offline", reason: "连接超时" })), "连接超时");
  assert.equal(hostSecondaryText(host({ name: "主力机", alias: "主力机", rawHost: "mac-pro.local" })), "mac-pro");
  assert.equal(hostSecondaryText(host({ status: "connected", rttMs: 22 })), "RTT 22ms");
  assert.equal(hostSecondaryText(host({ id: "local", kind: "local", name: "本机", rawHost: "本机" })), undefined);

  assert.equal(canReconnectHost(host({ kind: "local", status: "offline" })), false);
  assert.equal(canReconnectHost(host({ kind: "remote", status: "connected" })), false);
  assert.equal(canReconnectHost(host({ kind: "remote", status: "offline" })), true);
  assert.equal(canReconnectHost(host({ kind: "remote", status: "connecting" })), true);
});

test("relayHostLabel extracts URL host or falls back to raw text", () => {
  assert.equal(relayHostLabel("https://relay.example.com:8443/path"), "relay.example.com:8443");
  assert.equal(relayHostLabel("not a url"), "not a url");
  assert.equal(relayHostLabel(null), "");
});

test("p2pDiagView derives badge, tone, and fallback note", () => {
  const p2pRich: RemoteClientSnapshot["linkStatus"] = {
    kind: "p2p",
    p2pState: "active",
    p2pInfo: { ipFamily: "IPv4", localType: "srflx", remoteType: "host", rttMs: 18, hubCandidates: [], connectedAt: 0 },
    p2pNote: "ignored when p2pInfo present",
  };
  assert.deepEqual(p2pDiagView(p2pRich), {
    badge: "IPv4 · srflx ↔ host · 18ms",
    toneClass: "ok",
    note: undefined,
  });

  const fallback: RemoteClientSnapshot["linkStatus"] = {
    kind: "relay",
    p2pState: "fallback",
    p2pNote: "对称 NAT，走中继转发",
  };
  assert.deepEqual(p2pDiagView(fallback), {
    badge: "已回退中继",
    toneClass: "warn",
    note: "对称 NAT，走中继转发",
  });

  assert.deepEqual(p2pDiagView({ kind: "relay", p2pState: "connecting" }), {
    badge: "正在 P2P 直连…",
    toneClass: "",
    note: undefined,
  });
});

test("inviteExpiryState, toneChipClass, and hostActionErrorText behave accurately", () => {
  const now = new Date("2026-12-01T12:00:00Z");
  assert.deepEqual(inviteExpiryState(undefined, now), { left: "", expired: false });
  assert.deepEqual(
    inviteExpiryState({ code: "ca1-x", expires_at: "2026-12-01T12:05:30Z" } as never, now),
    { left: "5:30", expired: false },
  );
  assert.deepEqual(
    inviteExpiryState({ code: "ca1-x", expires_at: "2026-12-01T11:59:00Z" } as never, now),
    { left: "", expired: true },
  );
  assert.equal(toneChipClass("muted"), "");
  assert.equal(toneChipClass("ok"), "ok");
  assert.equal(
    hostActionErrorText("forbidden", true),
    "forbidden（这个窗口的凭据不到 admin：在主机本机打开这一页）",
  );
});
