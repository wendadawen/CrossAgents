import assert from "node:assert/strict";
import { test } from "node:test";
import { fields, plainText, toolChanges, toolError, toolFailed, toolShowsStat, toolState, type Call } from "./toolcall.ts";
import { sameToolKey, sameToolLifecycle, projectToolObservation } from "./toolcallObservation.ts";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";

const change = { path: "README.md", kind: "update", diff: "- old\n+ new" };
const key = { agent_id: "agent", session_instance_id: "session", message_id: "turn", vendor_call_id: "call" };
const succeeded: ToolLifecycle = { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } };
const failed: ToolLifecycle = { state: "terminal", outcome: { kind: "failed", evidence: { source: "vendor_failed", driver: "codex-native" } } };
const unknown: ToolLifecycle = { state: "terminal", outcome: { kind: "unknown", evidence: { source: "legacy_missing_evidence" } } };

const call = (lifecycle: ToolLifecycle, detail?: Call["detail"]): Call => ({ key, lifecycle, detail });

test("only confirmed success reports changed files, even with conflicting display text", () => {
  const detail = { changes: [change], error: "permission denied", result: "conflict: not recruited", exit_code: 7 };
  for (const lifecycle of [failed, unknown, { state: "running" } as const]) {
    assert.equal(toolShowsStat(call(lifecycle, detail)), false);
    assert.deepEqual(toolChanges(call(lifecycle, detail)), []);
  }
  assert.equal(toolFailed(call(succeeded, detail)), false);
  assert.deepEqual(toolChanges(call(succeeded, detail)), [change]);
  assert.equal(toolError(call(succeeded, detail)), undefined);
});

test("classification is independent of slim payloads, legacy identity and refusal prose", () => {
  const detail = { changes: [], result: JSON.stringify({ content: [{ type: "text", text: "conflict: not recruited" }] }) };
  const refused: ToolLifecycle = { state: "terminal", outcome: { kind: "refused", evidence: { source: "vendor_declined", driver: "codex-native" } } };
  const cancelled: ToolLifecycle = { state: "terminal", outcome: { kind: "cancelled", evidence: { source: "vendor_cancelled", driver: "codex-native" } } };
  for (const [lifecycle, state] of [[succeeded, "succeeded"], [failed, "failed"], [refused, "refused"], [cancelled, "cancelled"], [unknown, "unknown"]] as const) {
    assert.equal(toolState(call(lifecycle)), state);
    assert.equal(toolState(call(lifecycle, detail)), state);
  }
  assert.equal(toolState({ key: null, lifecycle: succeeded, detail }), "unknown");
  assert.equal(toolError(call(refused, detail)), "conflict: not recruited");
  assert.equal(toolError(call(unknown, detail)), undefined);
});

test("strong identity includes agent, session, turn and vendor call", () => {
  assert.ok(sameToolKey(key, { ...key }));
  for (const field of Object.keys(key) as (keyof typeof key)[]) {
    assert.equal(sameToolKey(key, { ...key, [field]: "different" }), false);
  }
  assert.equal(sameToolKey(null, null), false);
});

test("MCP fields and plain text remain available for presentation", () => {
  const result = JSON.stringify({ agent: "Iris", model: "gpt-6-luna" });
  assert.deepEqual(fields(result), { agent: "Iris", model: "gpt-6-luna" });
  assert.equal(plainText(undefined), undefined);
});

test("lifecycle identity includes nested evidence and is independent of JSON field order", () => {
  const processExit: ToolLifecycle = { state: "terminal", outcome: { kind: "failed", evidence: { source: "executor", reason: { reason: "exited", code: 75 } } } };
  const same: ToolLifecycle = { outcome: { evidence: { reason: { code: 75, reason: "exited" }, source: "executor" }, kind: "failed" }, state: "terminal" };
  const timeout: ToolLifecycle = { state: "terminal", outcome: { kind: "failed", evidence: { source: "executor", reason: { reason: "lock_timeout" } } } };
  assert.equal(sameToolLifecycle(processExit, same), true);
  assert.equal(sameToolLifecycle(processExit, timeout), false);
});


test("first observation preserves delta and detail, with cumulative snapshot taking precedence", () => {
  const deltaOnly = projectToolObservation([], {
    id: key.agent_id, key, started: true, title: "Start", kind: "execute",
    lifecycle: { state: "running" }, output_delta: "initial-delta",
    detail_snapshot: { command: "printf log", changes: [] },
  });
  assert.ok(deltaOnly && deltaOnly !== "gap");
  assert.equal(deltaOnly.call.output, "initial-delta");
  assert.equal(deltaOnly.call.title, "printf log");
  assert.equal(deltaOnly.call.detail?.command, "printf log");
  const start = projectToolObservation([], {
    id: key.agent_id, key, started: true, title: "Start", kind: "execute",
    lifecycle: { state: "running" }, output_delta: "delta",
    detail_snapshot: { command: "printf log", output: "snapshot", changes: [] },
  });
  assert.ok(start && start !== "gap");
  assert.equal(start.call.title, "printf log");
  assert.equal(start.call.output, "snapshot");
  assert.equal(start.call.detail?.output, "snapshot");
  const next = projectToolObservation(start.items, {
    id: key.agent_id, key, started: false, title: null, kind: null,
    lifecycle: null, output_delta: "+tail", detail_snapshot: null,
  });
  assert.ok(next && next !== "gap");
  assert.equal(next.call.output, "snapshot+tail");
  assert.equal(next.call.detail?.output, "snapshot+tail");
});
