import assert from "node:assert/strict";
import { test } from "node:test";
import {
  appendRevokedNotice,
  buildRemoteConnectionState,
  formatRevokedNotice,
  isCancelledError,
  isUnauthorizedError,
  slotStatusString,
  transitionSlot,
  type SlotEvent,
  type SlotState,
} from "./slotMachine.ts";

test("transitionSlot enforces that revoked is strictly absorbing against every event", () => {
  const revoked: SlotState = { phase: "revoked", detail: "设备授权已被主机吊销" };
  const allEvents: SlotEvent[] = [
    { type: "connected" },
    { type: "dial_start", detail: "正在重连…" },
    { type: "dial_stage", detail: "握手完成" },
    { type: "offline", detail: "网络断开" },
    { type: "bg_pause" },
    { type: "revoked", detail: "新的原因" },
  ];

  for (const event of allEvents) {
    const next = transitionSlot(revoked, event);
    assert.deepEqual(next, revoked, `event ${event.type} must never leave revoked phase`);
  }
});

test("transitionSlot handles valid connecting/connected/offline/bg_pause/revoked transitions", () => {
  let state: SlotState = { phase: "connecting", detail: "init" };
  state = transitionSlot(state, { type: "dial_stage", detail: "正在通过中继握手…" });
  assert.deepEqual(state, { phase: "connecting", detail: "正在通过中继握手…" });

  state = transitionSlot(state, { type: "connected" });
  assert.deepEqual(state, { phase: "connected", detail: "" });

  // Stale dial_stage after connected is ignored
  state = transitionSlot(state, { type: "dial_stage", detail: "stale stage" });
  assert.deepEqual(state, { phase: "connected", detail: "" });

  state = transitionSlot(state, { type: "bg_pause" });
  assert.deepEqual(state, { phase: "offline", detail: "后台休眠中" });

  state = transitionSlot(state, { type: "dial_start", detail: "正在连接 Mac…" });
  assert.deepEqual(state, { phase: "connecting", detail: "正在连接 Mac…" });

  state = transitionSlot(state, { type: "offline", detail: "超时" });
  assert.deepEqual(state, { phase: "offline", detail: "超时" });

  state = transitionSlot(state, { type: "revoked", detail: "401" });
  assert.deepEqual(state, { phase: "revoked", detail: "401" });

  // Subsequent connected callback cannot overwrite revoked
  assert.deepEqual(transitionSlot(state, { type: "connected" }), { phase: "revoked", detail: "401" });
});

test("appendRevokedNotice formats, deduplicates, and chains multiple revoked hosts cleanly", () => {
  assert.equal(formatRevokedNotice("Mac-A"), "主机「Mac-A」的设备授权已被吊销，已自动移除");
  assert.equal(formatRevokedNotice("   "), "主机「未命名主机」的设备授权已被吊销，已自动移除");

  const first = appendRevokedNotice(undefined, "Mac-A");
  assert.equal(first, "主机「Mac-A」的设备授权已被吊销，已自动移除");
  assert.equal(appendRevokedNotice(first, "Mac-A"), first);

  const both = appendRevokedNotice(first, "Mac-B");
  assert.equal(
    both,
    "主机「Mac-A」的设备授权已被吊销，已自动移除；主机「Mac-B」的设备授权已被吊销，已自动移除",
  );
});

test("error classifiers and status strings match transport contract without legacy terms", () => {
  assert.equal(isUnauthorizedError({ code: "unauthorized" }), true);
  assert.equal(isUnauthorizedError({ status: 401 }), true);
  assert.equal(isUnauthorizedError({ code: "hub_offline", status: 0 }), false);
  assert.equal(isCancelledError({ code: "cancelled" }), true);
  assert.equal(isCancelledError({ code: "transport" }), false);

  assert.equal(slotStatusString(null), "offline: 尚未配对主机");
  assert.equal(slotStatusString({ phase: "connected", detail: "" }), "connected");
  assert.equal(slotStatusString({ phase: "connecting", detail: "dial" }), "connecting");
  assert.equal(slotStatusString({ phase: "offline", detail: "timeout" }), "offline: timeout");
  assert.equal(slotStatusString({ phase: "revoked", detail: "401" }), "offline: 401");

  const conn = buildRemoteConnectionState({
    active: null,
    hosts: [],
    defaultDeviceName: "我的 Android",
    revokedNotice: "已移除",
  });
  assert.deepEqual(conn, {
    bundledHub: false,
    activeHostId: "",
    hosts: [],
    defaultDeviceName: "我的 Android",
    revokedNotice: "已移除",
  });
});
