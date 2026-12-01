import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../../bridge";
import {
  hostActionErrorText,
  inferDefaultGoal,
  inviteExpiryState,
  nodeStatusChip,
  p2pDiagView,
  relayHostLabel,
  resolveEffectiveState,
  toneChipClass,
} from "./model.ts";

function remoteState(host = "old-host"): ConnectionState {
  return {
    mode: "remote",
    bundledHub: true,
    defaultDeviceName: "Mac",
    remote: {
      target: { host, port: 8443 },
      deviceName: "Laptop",
      pairedAt: "2026-12-01T00:00:00Z",
      via: "link",
    },
  } as unknown as ConnectionState;
}

test("resolveEffectiveState updates remote host from liveHub hostname when different", () => {
  const base = remoteState("10.0.0.1");
  assert.equal(resolveEffectiveState(base, "  mac-studio.local  ").remote?.target.host, "mac-studio.local");
  assert.equal(resolveEffectiveState(base, "10.0.0.1"), base);
  assert.equal(resolveEffectiveState(base, "   "), base);
  const local = { mode: "local", bundledHub: true, defaultDeviceName: "Mac" } as ConnectionState;
  assert.equal(resolveEffectiveState(local, "other"), local);
});

test("inferDefaultGoal picks host only when local with bundledHub, unpaired, and not pairing client", () => {
  assert.equal(inferDefaultGoal({ isPairingClient: false, mode: "local", bundledHub: true, hasPairedRemote: false }), "host");
  assert.equal(inferDefaultGoal({ isPairingClient: false, mode: "local", bundledHub: true, hasPairedRemote: true }), "join");
  assert.equal(inferDefaultGoal({ isPairingClient: false, mode: "local", bundledHub: false, hasPairedRemote: false }), "join");
  assert.equal(inferDefaultGoal({ isPairingClient: true, mode: "local", bundledHub: true, hasPairedRemote: false }), "join");
  assert.equal(inferDefaultGoal({ isPairingClient: false, mode: "remote", bundledHub: true, hasPairedRemote: true }), "join");
});

test("relayHostLabel extracts URL host or falls back to raw text", () => {
  assert.equal(relayHostLabel("https://relay.example.com:8443/path"), "relay.example.com:8443");
  assert.equal(relayHostLabel("not a url"), "not a url");
  assert.equal(relayHostLabel(null), "");
});

test("nodeStatusChip maps all node statuses cleanly", () => {
  assert.deepEqual(nodeStatusChip("connected"), { label: "已接入", toneClass: "ok" });
  assert.deepEqual(nodeStatusChip("connecting"), { label: "接入中", toneClass: "warn" });
  assert.deepEqual(nodeStatusChip("disabled"), { label: "已关闭", toneClass: "" });
  assert.deepEqual(nodeStatusChip("unsupported"), { label: "需更新中心", toneClass: "danger" });
  assert.deepEqual(nodeStatusChip("missing"), { label: "缺少组件", toneClass: "danger" });
  assert.deepEqual(nodeStatusChip("error: timeout"), { label: "离线", toneClass: "danger" });
  assert.equal(nodeStatusChip(undefined), undefined);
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
    "forbidden（这个窗口的凭据不到 admin：在中心本机打开这一页）",
  );
});
