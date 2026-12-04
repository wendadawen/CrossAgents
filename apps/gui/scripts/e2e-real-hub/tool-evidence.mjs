import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { hubRequest, waitUntil } from "./harness.mjs";

const terminal = (kind, source, data = {}) => ({ state: "terminal", outcome: { kind, evidence: { source, ...data } } });
const driver = "codex-native";
const success = terminal("succeeded", "vendor_completed", { driver });
const refusal = terminal("refused", "vendor_declined", { driver });
const unknown = terminal("unknown", "turn_ended_without_completion");
const cancelled = terminal("cancelled", "vendor_cancelled", { driver });
const failed = terminal("failed", "vendor_exit", { driver, code: 7 });

export async function createToolEvidenceFixture(hub, cwd) {
  const request = (method, path, body) => hubRequest(hub.port, method, path, { token: hub.token, body });
  const created = await request("POST", "/v1/agents", { name: "Tool evidence fixture", plugin: "claude", cwd });
  assert.equal(created.status, 201, created.text);
  const { id } = created.json();
  const first = randomUUID(), second = randomUUID(), session = randomUUID();
  const callKey = (message_id, vendor_call_id) => ({ agent_id: id, session_instance_id: session, message_id, vendor_call_id });
  const events = [];
  const push = (type, data) => events.push([type, { id, ...data }]);
  const observe = (key, data) => push("agent.tool_observed", { key, started: false, title: null, kind: null, lifecycle: null, output_delta: null, detail_snapshot: null, ...data });
  const open = (message_id, text) => {
    push("agent.input", { message_id, text, queued: false });
    push("agent.turn_started", { message_id });
    push("agent.tool_turn", { session_instance_id: session, message_id, vendor_turn_id: message_id });
  };
  const finish = message_id => push("agent.turn_completed", { message_id, stop_reason: "end_turn" });
  const action = "mcp__crossagents__agent_spawn";
  const firstCall = callKey(first, "reuse");
  const secondCall = callKey(second, "reuse");
  push("agent.tool_session", { session_instance_id: session, vendor_session_id: "session", message_id: null });
  open(first, "First tool evidence turn");
  observe(firstCall, { started: true, title: action, kind: null, lifecycle: { state: "running" } });
  observe(firstCall, { lifecycle: refusal, detail_snapshot: { arguments: '{"name":"first-only"}', result: "first-only detail", changes: [] } });
  finish(first);
  open(second, "Second tool evidence turn");
  observe(secondCall, { started: true, title: action, lifecycle: { state: "running" } });
  observe(secondCall, { lifecycle: success, detail_snapshot: { arguments: '{"name":"second-only"}', result: "conflict: successful prose second-only", changes: [] } });
  observe(firstCall, { output_delta: "late first-only log" });
  push("agent.tool_orphan", { session_instance_id: session, vendor_session_id: "session", vendor_turn_id: "missing", vendor_call_id: "reuse", vendor_request_id: null, reason: "unmatched_turn", lifecycle: failed });
  for (const [name, lifecycle] of [["unknown fixture", unknown], ["cancelled fixture", cancelled], ["failed fixture", failed]]) {
    const key = callKey(second, name);
    observe(key, { started: true, title: name, kind: "execute", lifecycle: { state: "running" } });
    observe(key, { lifecycle, detail_snapshot: { command: name, output: `${name} output`, exit_code: 0, changes: [] } });
  }
  push("agent.tool_call", { tool_call_id: "legacy", title: "legacy fixture", kind: "execute", status: "completed" });
  finish(second);
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [index, [type, data]] of events.entries()) {
      insert.run(randomUUID(), new Date(Date.now() - 30_000 + index).toISOString(), type, JSON.stringify(data), id, type === "agent.input" ? data.message_id : null);
    }
    db.exec("COMMIT");
  } finally { db.close(); }

  const get = async path => {
    const result = await request("GET", `/v1/agents/${id}/${path}`);
    assert.equal(result.status, 200, result.text);
    return result.json();
  };
  const full = await get("transcript");
  const slim = await get("transcript?slim=true");
  const turns = t => t.entries.filter(entry => entry.kind === "turn");
  assert.deepEqual(turns(full).map(turn => turn.items.length), [1, 5]);
  for (let i = 0; i < 2; i++) {
    const turn = turns(full)[i];
    const slimTurn = turns(slim)[i];
    assert.equal(turn.seq, slimTurn.seq);
    for (let j = 0; j < turn.items.length; j++) {
      const call = turn.items[j];
      const slimCall = slimTurn.items[j];
      assert.deepEqual(slimCall.key, call.key);
      assert.deepEqual(slimCall.lifecycle, call.lifecycle);
      const detail = await get(`turns/${turn.message_id}/tools/${encodeURIComponent(call.tool_call_id)}`);
      assert.deepEqual(detail.key, call.key);
      assert.deepEqual(detail.lifecycle, call.lifecycle);
      assert.deepEqual(detail.detail, call.detail);
      assert.equal(detail.output, call.output);
    }
  }
  assert.deepEqual(turns(full)[0].items[0].key, firstCall);
  assert.deepEqual(turns(full)[0].items[0].lifecycle, refusal);
  assert.deepEqual(turns(full)[1].items[0].key, secondCall);
  assert.deepEqual(turns(full)[1].items[0].lifecycle, success);
  assert.equal(turns(full)[0].items[0].output, "late first-only log");
  assert.equal(turns(full)[1].items[0].output, undefined);
  assert.equal(turns(full)[1].items.at(-1).key, null);
  assert.equal(turns(full)[1].items.at(-1).lifecycle.outcome.kind, "unknown");
  return { id };
}

export async function verifyToolEvidence(page, fixture, errors) {
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${fixture.id}`)}`);
  const ready = (expression, label) => waitUntil(page, expression, label, 15_000, errors);
  const cards = `Array.from(document.querySelectorAll('.action-line'))`;
  const headline = i => `${cards}[${i}].querySelector('button')`;
  await ready(`${cards}.length === 2`, "Two persisted action calls with reused vendor id");
  const headlines = await page.evaluate(`${cards}.map(card => card.querySelector('button').textContent)`);
  assert.match(headlines[0], /已拒绝/);
  assert.doesNotMatch(headlines[1], /失败|已拒绝|结果未知/);
  for (const [i, expected, other] of [[0, "first-only detail", "second-only"], [1, "second-only", "first-only"]]) {
    await page.evaluate(`${headline(i)}.click()`);
    await ready(`${cards}[${i}].innerText.includes(${JSON.stringify(expected)})`, `Lazy real Hub detail for call ${i}`);
    assert.equal(await page.evaluate(`${headline(i)}.textContent`), headlines[i]);
    assert.equal(await page.evaluate(`${cards}[${i}].innerText.includes(${JSON.stringify(other)})`), false);
  }
  await page.evaluate(`document.querySelectorAll('.ca-proc-toggle').forEach(button => { if (button.getAttribute('aria-expanded') === 'false') button.click(); })`);
  await ready(`document.body.innerText.includes('unknown fixture') && document.body.innerText.includes('legacy fixture')`, "Persisted unknown and orphan isolation");
  for (const [title, label] of [["unknown fixture", "结果未知"], ["legacy fixture", "结果未知"], ["cancelled fixture", "已取消"], ["failed fixture", "失败"]]) {
    const matching = await page.evaluate(`Array.from(document.querySelectorAll('.ca-proc-list')).some(list => Array.from(list.querySelectorAll('[class*="onelineMain"]')).some(row => row.textContent.includes(${JSON.stringify(title)}) && row.textContent.includes(${JSON.stringify(label)})))`);
    assert.ok(matching, `${title}: expected ${label}`);
  }
  console.log("[PASS] Real-Hub tool evidence — persisted outcomes, reused call identities, lazy detail isolation and orphan isolation");
}
