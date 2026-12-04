import assert from "node:assert/strict";
import { test } from "node:test";
import { presentSelfCheck, RECENT_CHECK_MS } from "./selfCheck.ts";

const now = Date.parse("2026-10-01T12:00:00Z");
const recent = new Date(now - 90_000).toISOString();
const old = new Date(now - RECENT_CHECK_MS).toISOString();
const message = "CLI output: /some/long/local/path\nsecond diagnostic line";

test("a recent success shows only its status, with technical details available on demand", () => {
  const result = presentSelfCheck({ status: "ok", checkedAt: recent, message, latencyMs: 1234 }, now);
  assert.equal(result.line, "自检通过");
  assert.equal(result.detail, `上次自检 · 1 分钟前 · 自检通过 · ${message} · 1.2s`);
  assert.equal(presentSelfCheck({ status: "ok", checkedAt: old }, now).line, undefined);
});

test("a real failure stays visible regardless of age and preserves its complete message", () => {
  for (const [status, label] of [["auth_required", "未登录"], ["quota_error", "额度不足"], ["network_error", "网络受阻"], ["protocol_failed", "协议异常"], ["failed", "自检失败"]]) {
    const result = presentSelfCheck({ status, checkedAt: old, message }, now);
    assert.equal(result.line, label);
    assert.ok(result.detail?.includes(message));
  }
  assert.equal(presentSelfCheck({ status: "failed" }, now).line, "自检失败");
});

test("in-progress, absent and invalid timestamps never manufacture a result or a date", () => {
  assert.equal(presentSelfCheck({ checking: true, status: "failed", checkedAt: recent }, now).line, "正在自检…");
  assert.deepEqual(presentSelfCheck({}, now), { line: undefined, detail: undefined });
  assert.equal(presentSelfCheck({ status: "failed", checkedAt: "invalid" }, now).detail, "上次自检 · 自检失败");
});
