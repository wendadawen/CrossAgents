import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { ToolCall } from "./toolcall.ts";
import { loadToolCallDetail } from "../state/toolDetail.ts";
import { hubEventBus } from "../hubEvents.ts";

test("the tool detail cache owner is the only production caller of the lazy endpoint", () => {
  const src = new URL("../", import.meta.url);
  const files = readdirSync(src, { recursive: true, encoding: "utf8" }).map(path => path.replaceAll("\\", "/"));
  const directReads = files.filter(path => /\.tsx?$/.test(path) && !path.endsWith(".test.ts"))
    .filter(path => /\bapi\.toolCallDetail\s*\(/.test(readFileSync(new URL(path, src), "utf8")));
  assert.deepEqual(directReads, ["state/toolDetail.ts"]);
});

const agent_id = "detail-agent";
const message_id = "shared-message";
const vendor_call_id = "vendor/opaque ?#%";
const success: ToolLifecycle = { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } };
const unknown: ToolLifecycle = { state: "terminal", outcome: { kind: "unknown", evidence: { source: "legacy_missing_evidence" } } };

function modern(session_instance_id: string): ToolCall {
  return {
    type: "tool_call", tool_call_id: vendor_call_id, title: "Tool", kind: null,
    key: { agent_id, message_id, session_instance_id, vendor_call_id },
    lifecycle: success, has_detail: true,
  };
}

test("lazy details address and cache the complete key or the explicit historical record", async () => {
  const first = modern("session-a");
  const second = modern("session-b");
  const legacy: ToolCall = { ...first, key: null, lifecycle: unknown };
  const requests: string[] = [];
  let legacyAmbiguous = false;
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async input => {
    const url = new URL(String(input), "http://hub");
    assert.equal(url.pathname, "/v1/agents/detail-agent/turns/shared-message/tools/vendor%2Fopaque%20%3F%23%25");
    const target = url.searchParams.get("target");
    const session = url.searchParams.get("session_instance_id");
    const expected = target === "legacy" ? legacy : session === "session-a" ? first : second;
    assert.equal(target, expected.key ? "key" : "legacy");
    assert.equal(session, expected.key?.session_instance_id ?? null);
    requests.push(url.search);
    if (target === "legacy" && legacyAmbiguous) return new Response("ambiguous tool detail", { status: 404 });
    return new Response(JSON.stringify({
      message_id, tool_call_id: vendor_call_id, key: expected.key, lifecycle: expected.lifecycle,
      output: session ?? "legacy",
    }));
  };
  try {
    const a = loadToolCallDetail(agent_id, message_id, first);
    assert.equal(loadToolCallDetail(agent_id, message_id, first), a);
    const b = loadToolCallDetail(agent_id, message_id, second);
    const old = loadToolCallDetail(agent_id, message_id, legacy);
    assert.deepEqual((await Promise.all([a, b, old])).map(res => res.output), ["session-a", "session-b", "legacy"]);
    assert.deepEqual(requests, ["?target=key&session_instance_id=session-a", "?target=key&session_instance_id=session-b", "?target=legacy"]);
    for (const call of [first, second, legacy]) {
      assert.equal((await loadToolCallDetail(agent_id, message_id, call)).output, call.key?.session_instance_id ?? "legacy");
    }
    assert.equal(requests.length, 3);
    // A valid cached key cannot bypass the selected agent, turn or vendor scope.
    await assert.rejects(loadToolCallDetail("different-agent", message_id, first), /不匹配/);
    await assert.rejects(loadToolCallDetail(agent_id, "different-message", first), /不匹配/);
    await assert.rejects(loadToolCallDetail(agent_id, message_id, { ...first, tool_call_id: "different-vendor" }), /不匹配/);
    const missingKey = { ...legacy, key: undefined } as unknown as ToolCall;
    await assert.rejects(loadToolCallDetail(agent_id, message_id, missingKey), /不匹配/);
    assert.equal(requests.length, 3);
    legacyAmbiguous = true;
    hubEventBus.dispatch(JSON.stringify({ type: "agent.tool_call", data: { id: agent_id, tool_call_id: vendor_call_id } }));
    await assert.rejects(loadToolCallDetail(agent_id, message_id, legacy), /ambiguous tool detail/);
    assert.equal((await loadToolCallDetail(agent_id, message_id, first)).output, "session-a");
    assert.equal(requests.length, 4);
  } finally {
    globalThis.fetch = originalFetch;
  }
});
