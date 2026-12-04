import assert from "node:assert/strict";
import { test } from "node:test";
import { PERMISSION_OPTIONS, configWithPermission, cursorCannotGuard, cursorMcpWarning, permissionHint, permissionOf } from "./permission.ts";

test("permissionOf reads the three stored states and treats anything else as follow-the-run", () => {
  assert.equal(permissionOf({ config: { permission: "guard" } }), "guard");
  assert.equal(permissionOf({ config: { permission: "bypass" } }), "bypass");
  assert.equal(permissionOf({ config: { permission: "deny" } }), "deny");
  assert.equal(permissionOf({ config: {} }), null);
  assert.equal(permissionOf({ config: { permission: "whatever" } }), null);
  assert.equal(permissionOf({ config: null }), null);
  assert.equal(permissionOf({}), null);
});

test("the form offers four choices, each with its line, starting at follow-the-run", () => {
  assert.deepEqual(
    PERMISSION_OPTIONS.map((o) => o.value),
    [null, "guard", "bypass", "deny"],
  );
  for (const option of PERMISSION_OPTIONS) assert.ok(option.label && option.hint && option.short);
});

test("configWithPermission writes the choice into a createAgent body and 跟随 removes it", () => {
  assert.deepEqual(configWithPermission({ account: "a" }, "bypass"), { account: "a", permission: "bypass" });
  assert.deepEqual(configWithPermission({ account: "a", permission: "deny" }, "guard"), { account: "a", permission: "guard" });
  // 跟随 stores nothing, so a template's own permission is not handed to the new agent.
  assert.deepEqual(configWithPermission({ account: "a", permission: "deny" }, null), { account: "a" });
  assert.deepEqual(configWithPermission(null, "bypass"), { permission: "bypass" });
  assert.deepEqual(configWithPermission({}, null), {});
});

test("native Cursor cannot guard on Windows, and only there", () => {
  assert.equal(cursorCannotGuard(true, true), true);
  assert.equal(cursorCannotGuard(true, false), false);
  assert.equal(cursorCannotGuard(false, true), false);
  assert.equal(cursorCannotGuard(false, false), false);
});

test("Cursor MCP warnings distinguish explicit bypass, controlled and historical sessions", () => {
  assert.equal(cursorMcpWarning(undefined), undefined);
  assert.equal(cursorMcpWarning("acp_eligible"), undefined);
  assert.match(cursorMcpWarning("controlled")!, /沙箱/);
  assert.match(cursorMcpWarning("explicit_bypass_required")!, /明确/);
  assert.match(cursorMcpWarning("headless_history")!, /旧会话/);
  assert.match(cursorMcpWarning("invalid_acp_id")!, /会话 ID/);
  assert.match(cursorMcpWarning("acp_resume_restricted", null)!, /才可恢复/);
  assert.equal(cursorMcpWarning("acp_resume_restricted", "bypass"), undefined);
  assert.match(cursorMcpWarning("headless_history", "bypass", false)!, /旧会话/);
  assert.equal(cursorMcpWarning("headless_history", "bypass", true), undefined);
  assert.equal(cursorMcpWarning("controlled", "bypass"), undefined);
  assert.match(cursorMcpWarning("acp_eligible", null)!, /明确/);
  assert.match(permissionHint("bypass", true)!, /无同等沙箱/);
  assert.match(permissionHint(null, true)!, /调用受限/);
  assert.doesNotMatch(permissionHint("bypass")!, /Cursor/);
});
