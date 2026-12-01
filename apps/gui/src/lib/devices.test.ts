import assert from "node:assert/strict";
import { test } from "node:test";
import type { Device } from "@bindings/Device";
import { isOnline, isThisWindow, KIND_LABELS, LEVEL_LABELS, ONLINE_WITHIN_MS, sortDevices } from "./devices.ts";

const at = (minutes: number) => new Date(2026, 9, 22, 14, 30 - minutes).toISOString();

function device(init: Partial<Device> & { name: string }): Device {
  return {
    id: init.name,
    kind: "client",
    level: "write",
    created_at: at(60),
    last_seen_at: at(5),
    ...init,
  };
}

test("active client devices keep the hub's order; nodes and any stale revoked rows are excluded", () => {
  const old = device({ name: "旧笔记本", revoked_at: at(10) });
  const desktop = device({ name: "工作站" });
  const phone = device({ name: "手机" });
  const node = device({ name: "build-node", kind: "node", level: "read" });
  const revokedLast = device({ name: "上个月的机器", revoked_at: at(1) });

  assert.deepEqual(sortDevices([old, desktop, node, phone, revokedLast]).map((d) => d.name), ["工作站", "手机"]);
  assert.deepEqual(sortDevices([]), []);
});

test("kind and level read in the page's words", () => {
  assert.equal(KIND_LABELS.client, "客户端");
  assert.equal(KIND_LABELS.node, "节点");
  assert.equal(LEVEL_LABELS.read, "只读");
  assert.equal(LEVEL_LABELS.write, "读写");
  assert.equal(LEVEL_LABELS.admin, "管理");
});

test("online means seen within five minutes; revoked or never seen is not", () => {
  const now = Date.parse("2026-10-22T14:30:00Z");
  const seen = (ms: number) => new Date(now - ms).toISOString();
  assert.equal(isOnline({ last_seen_at: seen(60_000) }, now), true);
  assert.equal(isOnline({ last_seen_at: seen(ONLINE_WITHIN_MS) }, now), true);
  assert.equal(isOnline({ last_seen_at: seen(ONLINE_WITHIN_MS + 1000) }, now), false);
  assert.equal(isOnline({}, now), false);
  assert.equal(isOnline({ last_seen_at: seen(1000), revoked_at: seen(500) }, now), false);
  assert.equal(isOnline({ last_seen_at: "nonsense" }, now), false);
});

test("this window is the remote device id, only when remote", () => {
  assert.equal(isThisWindow({ id: "a" }, "a"), true);
  assert.equal(isThisWindow({ id: "a" }, "b"), false);
  assert.equal(isThisWindow({ id: "a" }, undefined), false);
});
