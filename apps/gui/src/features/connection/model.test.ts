import assert from "node:assert/strict";
import { test } from "node:test";
import type { RemoteClientSnapshot } from "../../bridge";
import type { HostSummary } from "../../state/hostTypes";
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
    hubId: "hub-1",
    name: "Mac-Mini",
    rawHost: "Mac-Mini.local",
    status: "connected",
    path: "direct",
    via: "link",
    waitingCount: 0,
    runningCount: 0,
    ...overrides,
  };
}

test("hostStatusBadge maps uniform host connection states cleanly", () => {
  assert.deepEqual(hostStatusBadge(host({ status: "connected", path: "direct", via: "direct" })), {
    label: "直连",
    toneClass: "ok",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "connected", path: "direct", via: "link" })), {
    label: "P2P 直连",
    toneClass: "ok",
  });
  assert.deepEqual(hostStatusBadge(host({ status: "connected", path: "relay", via: "link" })), {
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
  assert.equal(hostSecondaryText(host({ status: "connected", rttMs: 22 })), "RTT 22ms");
  assert.equal(hostSecondaryText(host({ status: "connected", rttMs: undefined })), undefined);

  assert.equal(canReconnectHost(host({ via: "direct", status: "offline" })), true);
  assert.equal(canReconnectHost(host({ via: "link", status: "connected" })), false);
  assert.equal(canReconnectHost(host({ via: "link", status: "offline" })), true);
  assert.equal(canReconnectHost(host({ via: "link", status: "connecting" })), true);
  assert.equal(canReconnectHost(host({ via: "link", status: "revoked" })), false);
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
    p2pNote: "原生 QUIC P2P 直连",
  };
  assert.deepEqual(p2pDiagView(p2pRich), {
    badge: "P2P 直连",
    toneClass: "ok",
    note: "原生 QUIC P2P 直连",
  });

  const fallback: RemoteClientSnapshot["linkStatus"] = {
    kind: "relay",
    p2pState: "fallback",
    p2pNote: "原生 QUIC 经中继",
  };
  assert.deepEqual(p2pDiagView(fallback), {
    badge: "经中继转发",
    toneClass: "warn",
    note: "原生 QUIC 经中继",
  });

  assert.deepEqual(p2pDiagView({ kind: "relay", p2pState: "connecting" }), {
    badge: "正在连接…",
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
  assert.match(hostActionErrorText("forbidden", true), /管理员权限/);
  assert.equal(hostActionErrorText("offline", false), "offline");
});
