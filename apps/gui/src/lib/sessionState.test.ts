import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import type { Event as HubEvent } from "@bindings/Event";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import {
  applyEarlierPage,
  assertValidTranscript,
  isSessionEventRelevant,
  reconcileTranscriptWithBuffer,
  shouldAcceptTranscriptResponse,
  transcriptContainsMessage,
} from "./sessionState.ts";
import { applyEvent, applyTranscriptEvent, receiptOf, pendingReceipts, turnsOf } from "./transcriptFold.ts";

const makeTranscript = (lastSeq: number, messageIds: string[] = []): Transcript =>
  ({
    agent: { id: "agent-1", name: "Nova" },
    driver: "codex",
    capabilities: null,
    delivery: { state: "idle", queued: 0 },
    entries: messageIds.map((message_id, i): TimelineEntry => ({
      kind: "receipt", seq: i + 1, at: "2026-11-28T00:00:00Z", message_id,
    })),
    messages: messageIds.map((message_id, i) => ({ accepted_seq: i + 1, accepted_at: "2026-11-28T00:00:00Z", execution_seq: null, message_id, input: "hi", from: null })),
    pending: [], active_turn: null, early_steer_reads: [],
    usage: null,
    team: [],
    last_seq: lastSeq,
  }) as unknown as Transcript;

const timestamp = "2026-11-28T00:00:00Z";
function seedTurn(t: Transcript) {
  const receipt = t.messages[0];
  receipt.execution_seq = receipt.accepted_seq + 1;
  const turn: Extract<TimelineEntry, { kind: "turn" }> = {
    kind: "turn", seq: receipt.execution_seq, message_id: receipt.message_id, started_at: timestamp,
    completed_at: null, stop_reason: null, items: [],
  };
  t.entries.push(turn);
  return turn;
}

const inputEvent = (seq: number, messageId: string, agentId = "agent-1"): HubEvent =>
  ({
    seq,
    id: `ev-${seq}`,
    ts: "2026-11-28T00:00:01Z",
    schema: 1,
    type: "agent.input",
    data: { id: agentId, message_id: messageId, text: "hi", queued: false },
  }) as unknown as HubEvent;

test("reconcileTranscriptWithBuffer replays only this agent's newer in-flight SSE events", () => {
  const snapshot = makeTranscript(10, []);
  const noise = Array.from({ length: 600 }, (_, i) => inputEvent(11 + i, `other-${i}`, "agent-other"));
  const buffered = [inputEvent(9, "m-old"), ...noise, inputEvent(702, "m-2"), inputEvent(701, "m-1")];
  const next = reconcileTranscriptWithBuffer(snapshot, buffered, applyEvent);
  assert.deepEqual(
    next.messages.map((x) => x.message_id),
    ["m-1", "m-2"],
  );
  assert.equal(next.last_seq, 702);
});

test("shouldAcceptTranscriptResponse enforces strict monotonicity and never rolls back ABCD to AB", () => {
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 1,
      applied: 2,
      current: makeTranscript(20),
      incoming: makeTranscript(25),
    }),
    false,
  );
  // Regression guard for ABCD -> AB rollback: a stale snapshot (seq 45) MUST be rejected
  // when live state is already at seq 50.
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 3,
      applied: 2,
      current: makeTranscript(50, ["A", "B", "C", "D"]),
      incoming: makeTranscript(45, ["A", "B"]),
    }),
    false,
  );
  // Equal seq must never shrink entry count.
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 3,
      applied: 2,
      current: makeTranscript(50, ["A", "B", "C", "D"]),
      incoming: makeTranscript(50, ["A", "B"]),
    }),
    false,
  );
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 3,
      applied: 2,
      current: makeTranscript(50, ["A", "B", "C", "D"]),
      incoming: makeTranscript(55, ["A", "B", "C", "D"]),
    }),
    true,
  );
});

test("transcriptContainsMessage detects turns and steered messages", () => {
  const t = makeTranscript(5, ["m1"]);
  seedTurn(t).items.push({ type: "steer", message_id: "m-steer", text: "now", parent_message_id: "m1", from: null, seq: 3, accepted_at: timestamp, read_at: null });
  assert.equal(transcriptContainsMessage(t, "m1"), true);
  assert.equal(transcriptContainsMessage(t, "m-steer"), true);
  assert.equal(transcriptContainsMessage(t, "missing"), false);
});

test("pre-turn and idle warnings become first-class timeline notices, and duplicate inputs deduplicate", () => {
  let t = makeTranscript(0, []);
  t = applyEvent(t, {
    seq: 1,
    id: "w1",
    ts: "2026-12-01T00:00:01Z",
    schema: 1,
    type: "agent.warning",
    data: { id: "agent-1", message: "Antigravity CLI（agy）不支持按单次会话临时挂载 MCP" },
  } as unknown as HubEvent);
  assert.equal(t.entries.length, 1);
  assert.equal(t.entries[0].kind, "notice");
  if (t.entries[0].kind === "notice") {
    assert.equal(t.entries[0].level, "warning");
    assert.match(t.entries[0].message, /Antigravity CLI/);
  }
  // Duplicate input with identical message_id does not add a second turn.
  t = applyEvent(t, inputEvent(2, "A"));
  t = applyEvent(t, inputEvent(3, "A"));
  assert.equal(t.messages.length, 1);
  assert.equal(t.last_seq, 3);

  // A missing receipt on a partial page needs a recovery snapshot.
  t = { ...t, has_more: true };
  const orphan = applyTranscriptEvent(t, {
    seq: 4,
    id: "ts4",
    ts: "2026-12-01T00:00:04Z",
    schema: 1,
    type: "agent.turn_started",
    data: { id: "agent-1", message_id: "missing-turn" },
  } as unknown as HubEvent);
  assert.equal(orphan.gap, true);
  assert.equal(orphan.transcript.last_seq, 3);
});

test("assertValidTranscript accepts valid v4 transcripts and rejects legacy/malformed payloads", () => {
  const valid = makeTranscript(7, ["m1"]);
  assert.equal(assertValidTranscript(valid), valid);

  const expectedError = /Hub 返回的对话数据格式不兼容，请重启升级 Hub 后重试/;
  // Legacy v0.5 payload using `turns` instead of `entries`.
  assert.throws(
    () =>
      assertValidTranscript({
        agent: { id: "agent-1", name: "Nova" },
        turns: [{ message_id: "m1" }],
        last_seq: 1,
      }),
    expectedError,
  );
  for (const bad of [
    null,
    undefined,
    "not-an-object",
    {},
    { entries: [], last_seq: "1", agent: { id: "a1" } },
    { entries: [], last_seq: Number.NaN, agent: { id: "a1" } },
    { entries: [], last_seq: 1, agent: null },
    { entries: [], last_seq: 1, agent: "a1" },
    { entries: [], last_seq: 1, agent: { name: "missing-id" } },
  ]) {
    assert.throws(() => assertValidTranscript(bad), expectedError);
  }
});

test("API_VERSION matches v4 across Rust api-types and GUI hubEvents", () => {
  const rustSrc = readFileSync(new URL("../../../../crates/api-types/src/devices.rs", import.meta.url), "utf8");
  const guiSrc = readFileSync(new URL("../hubEvents.ts", import.meta.url), "utf8");
  const rustMatch = rustSrc.match(/pub const API_VERSION:\s*&str\s*=\s*"([^"]+)";/);
  const guiMatch = guiSrc.match(/export const API_VERSION\s*=\s*"([^"]+)";/);
  assert.ok(rustMatch, "crates/api-types/src/devices.rs must declare API_VERSION");
  assert.ok(guiMatch, "apps/gui/src/hubEvents.ts must declare API_VERSION");
  assert.equal(rustMatch[1], "v4");
  assert.equal(guiMatch[1], rustMatch[1]);
});

test("applyEarlierPage prepends older entries only onto the conversation the request started from", () => {
  const asked = makeTranscript(5, ["m3", "m4", "m5"]);
  asked.entries = asked.entries.map((entry) => ({ ...entry, seq: entry.seq + 2 }));
  asked.messages = asked.messages.map((receipt) => ({ ...receipt, accepted_seq: receipt.accepted_seq + 2 }));
  const older = { ...makeTranscript(5, ["m1", "m2"]), has_more: false };
  const merged = applyEarlierPage(asked, asked, older);
  assert.equal(merged?.has_more, false);
  assert.equal(merged?.entries.length, 5);

  const otherAgent = { ...asked, agent: { ...asked.agent, id: "agent-2" } };
  assert.equal(applyEarlierPage(asked, otherAgent, older), undefined);
  assert.equal(applyEarlierPage(asked, undefined, older), undefined);
  const moved = { ...asked, entries: asked.entries.slice(1) };
  assert.equal(applyEarlierPage(asked, moved, older), undefined);
});

test("isSessionEventRelevant rejects unrelated agents even before first transcript snapshot arrives", () => {
  assert.equal(isSessionEventRelevant(inputEvent(1, "m1", "agent-1"), undefined, "agent-1"), true);
  assert.equal(isSessionEventRelevant(inputEvent(2, "m2", "agent-other"), undefined, "agent-1"), false);
  const t = makeTranscript(5, ["m1"]);
  assert.equal(isSessionEventRelevant(inputEvent(6, "m3", "agent-1"), t, "agent-1"), true);
  assert.equal(isSessionEventRelevant(inputEvent(7, "m4", "agent-other"), t, "agent-1"), false);
});

test("recovery snapshot and buffered SSE preserve the complete command log", () => {
  const snapshot = makeTranscript(10, ["running"]);
  const turn = seedTurn(snapshot);
  turn.items = [{ type: "tool_call", tool_call_id: "cmd", title: "printf log", kind: "execute", status: "in_progress", output: "prefix\n", detail: { command: "printf log", changes: [] } }];
  const call = { id: "agent-1", tool_call_id: "cmd" };
  const event = (seq: number, type: HubEvent["type"], data: object) => ({ seq, type, data, ts: timestamp }) as HubEvent;
  const result = reconcileTranscriptWithBuffer(snapshot, [
    event(12, "agent.tool_detail", { ...call, detail: { exit_code: 7, changes: [] } }),
    event(11, "agent.tool_output", { ...call, text: "suffix\n" }),
    event(13, "agent.tool_call_updated", { ...call, title: "Finished", status: "failed" }),
  ], applyEvent);
  assert.deepEqual(turnsOf(result)[0].items[0], {
    type: "tool_call", tool_call_id: "cmd", title: "printf log", kind: "execute", status: "failed",
    output: "prefix\nsuffix\n", detail: { command: "printf log", exit_code: 7, changes: [] },
  });
  assert.equal(result.last_seq, 13);
});

test("duplicate tool starts in the audited sequences preserve one row across snapshot recovery and live SSE", () => {
  // Reproduce the two-start/one-completion ordering using representative payloads.
  for (const [first, repeated, completed] of [[14519, 14551, 14659], [14641, 14865, 15094]]) {
    const initial = makeTranscript(first - 1, ["first"]);
    const turn = seedTurn(initial);
    const call = { id: "agent-1", tool_call_id: "reused-call" };
    const event = (seq: number, type: HubEvent["type"], data: object): HubEvent =>
      ({ seq, id: `ev-${seq}`, type, data, ts: timestamp, schema: 1 }) as HubEvent;

    const prefix = [
      event(first, "agent.tool_call", { ...call, title: "Run", kind: "execute", status: "in_progress" }),
      event(first + 1, "agent.tool_detail", { ...call, detail: { command: "printf log", cwd: "/repo", changes: [] } }),
      event(first + 2, "agent.tool_output", { ...call, text: "prefix\n" }),
      event(first + 3, "agent.output", { id: call.id, stream: "text", text: "interleaved" }),
    ];
    const suffix = [
      event(repeated, "agent.tool_call", { ...call, title: "Run again", kind: null, status: "in_progress" }),
      event(repeated + 1, "agent.tool_output", { ...call, text: "suffix\n" }),
      event(repeated + 2, "agent.tool_detail", { ...call, detail: { exit_code: 7, changes: [] } }),
      event(completed, "agent.tool_call_updated", { ...call, title: "Finished", status: "failed" }),
      event(completed + 1, "agent.tool_call", { ...call, title: "Late start", kind: null, status: "in_progress" }),
      event(completed + 2, "agent.tool_call_updated", { ...call, title: "Late update", status: "in_progress" }),
      event(completed + 3, "agent.tool_call", { ...call, id: "other-agent", title: "Unrelated", kind: "read", status: "in_progress" }),
      event(completed + 4, "agent.tool_output", { ...call, id: "other-agent", text: "unrelated" }),
    ];
    const live = [...prefix, ...suffix].reduce(applyEvent, initial);
    // The HTTP response is already partway through the tool call, with later events buffered.
    const snapshot = makeTranscript(first + 3, ["first"]);
    const snapshotTurn = seedTurn(snapshot);
    snapshotTurn.last_output_at = timestamp;
    snapshotTurn.items = [
      { type: "tool_call", tool_call_id: call.tool_call_id, title: "printf log", kind: "execute", status: "in_progress", output: "prefix\n", detail: { command: "printf log", cwd: "/repo", changes: [] } },
      { type: "output", stream: "text", text: "interleaved" },
    ];
    const recovered = reconcileTranscriptWithBuffer(snapshot, [...prefix, ...suffix].reverse(), applyEvent);
    const expected = [
      { type: "tool_call", tool_call_id: call.tool_call_id, title: "printf log", kind: "execute", status: "failed", output: "prefix\nsuffix\n", detail: { command: "printf log", cwd: "/repo", exit_code: 7, changes: [] } },
      { type: "output", stream: "text", text: "interleaved" },
    ];
    assert.deepEqual(turnsOf(live)[0].items, expected);
    assert.deepEqual(recovered, live);
    assert.equal(recovered.last_seq, completed + 2);

    const next = [
      event(completed + 5, "agent.turn_completed", { id: call.id, message_id: "first", stop_reason: "end_turn" }),
      event(completed + 6, "agent.tool_output", { ...call, text: "late\n" }),
      inputEvent(completed + 7, "next"),
      event(completed + 8, "agent.tool_call", { ...call, title: "Late start after turn", kind: null, status: "in_progress" }),
    ].reduce(applyEvent, recovered);
    assert.equal(turnsOf(next).length, 1);
    assert.equal(receiptOf(next, "next")?.execution_seq, null);
    assert.deepEqual(turnsOf(next)[0].items, [{ ...expected[0], output: "prefix\nsuffix\nlate\n" }, expected[1]]);
    const reused = [
      event(completed + 9, "agent.turn_started", { id: call.id, message_id: "next" }),
      event(completed + 10, "agent.tool_call", { ...call, title: "New turn", kind: "read", status: "in_progress" }),
      event(completed + 11, "agent.tool_output", { ...call, text: "new turn" }),
    ].reduce(applyEvent, next);
    assert.deepEqual(turnsOf(reused)[0].items, turnsOf(next)[0].items);
    assert.deepEqual(turnsOf(reused)[1].items, [
      { type: "tool_call", tool_call_id: call.tool_call_id, title: "New turn", kind: "read", status: "in_progress", output: "new turn" },
    ]);
    const finished = [
      event(completed + 12, "agent.tool_call_updated", { ...call, title: "Finished", status: "completed" }),
      event(completed + 13, "agent.tool_call", { ...call, title: "Late start", kind: null, status: "in_progress" }),
      event(completed + 14, "agent.tool_call_updated", { ...call, title: "Late update", status: "pending" }),
    ].reduce(applyEvent, reused);
    assert.deepEqual(turnsOf(finished)[0].items, turnsOf(reused)[0].items);
    assert.deepEqual(turnsOf(finished)[1].items, [
      { type: "tool_call", tool_call_id: call.tool_call_id, title: "Finished", kind: "read", status: "completed", output: "new turn" },
    ]);
  }
});

test("late tool events on slim history request a full prefix instead of presenting partial detail", () => {
  const slim = makeTranscript(20, ["completed"]);
  const turn = seedTurn(slim);
  turn.completed_at = timestamp;
  const call = { id: "agent-1", tool_call_id: "cmd" };
  turn.items = [{ type: "tool_call", tool_call_id: "cmd", title: "printf log", kind: "execute", status: "completed", has_detail: true }];
  const event = (seq: number, type: HubEvent["type"], data: object) => ({ seq, type, data, ts: timestamp }) as HubEvent;
  const suffix = [
    event(21, "agent.tool_call", { ...call, title: "Late start", kind: null, status: "in_progress" }),
    event(22, "agent.tool_output", { ...call, text: "suffix\n" }),
    event(23, "agent.tool_detail", { ...call, detail: { exit_code: 0, changes: [] } }),
  ];
  for (const delta of suffix) {
    const result = applyTranscriptEvent(slim, delta);
    assert.equal(result.gap, true);
    assert.equal(result.transcript, slim);
  }
  const full = makeTranscript(20, ["completed"]);
  const fullTurn = seedTurn(full);
  fullTurn.completed_at = timestamp;
  fullTurn.items = [{ type: "tool_call", tool_call_id: "cmd", title: "printf log", kind: "execute", status: "completed", output: "prefix\n", detail: { command: "printf log", changes: [] } }];
  const recovered = reconcileTranscriptWithBuffer(full, suffix, applyEvent);
  assert.deepEqual(turnsOf(recovered)[0].items, [{
    type: "tool_call", tool_call_id: "cmd", title: "printf log", kind: "execute", status: "completed", output: "prefix\nsuffix\n",
    detail: { command: "printf log", exit_code: 0, changes: [] },
  }]);
});


test("Rust shared queue trace: incremental, replay and serialized reload preserve canonical anchors", () => {
  const trace = JSON.parse(readFileSync(new URL("../../../../crates/hub/src/runtime/transcript/tests/queue_trace.json", import.meta.url), "utf8")) as {
    agent_id: string; events: HubEvent[]; entry_seqs: number[]; receipt_seqs: number[]; execution_seqs: number[]; queue_at_seq: Record<string, string[]>;
  };
  const baseline = makeTranscript(0);
  baseline.agent.id = trace.agent_id;
  let live = baseline;
  let reloaded = baseline;
  for (const [index, event] of trace.events.entries()) {
    const result = applyTranscriptEvent(live, event);
    assert.equal(result.gap, false, `event ${event.seq}`);
    live = result.transcript;
    reloaded = applyEvent(assertValidTranscript(JSON.parse(JSON.stringify(reloaded))), event);
    assert.deepEqual(JSON.parse(JSON.stringify(live)), JSON.parse(JSON.stringify(reloaded)));
    assert.deepEqual(live, trace.events.slice(0, index + 1).reduce(applyEvent, baseline));
    const pending = trace.queue_at_seq[event.seq];
    if (pending) {
      assert.deepEqual(live.pending, pending);
      assert.deepEqual(pendingReceipts(live).map((m) => m.message_id), pending);
      // The Rust trace checks a one-entry page as well, with active execution and all inbox
      // receipts hydrated outside that page. This projection follows the Hub page contract.
      const entries = live.entries.slice(-1);
      const active_turn = turnsOf(live).find((turn) => !turn.completed_at && !entries.some((entry) => entry.seq === turn.seq)) ?? null;
      const referenced = new Set([...pending, ...entries.flatMap((entry) => entry.kind === "receipt" || entry.kind === "turn" ? [entry.message_id] : []), ...(active_turn ? [active_turn.message_id] : [])]);
      const page = assertValidTranscript(JSON.parse(JSON.stringify({ ...live, entries, active_turn, messages: live.messages.filter((receipt) => referenced.has(receipt.message_id)), has_more: live.entries.length > 1 })));
      assert.deepEqual(pendingReceipts(page).map((receipt) => receipt.message_id), pending);
      assert.equal(turnsOf(page).find((turn) => !turn.completed_at)?.message_id, turnsOf(live).find((turn) => !turn.completed_at)?.message_id);
    }
  }
  assert.deepEqual(live.messages.map((m) => m.accepted_seq), trace.receipt_seqs);
  assert.deepEqual(live.entries.map((e) => e.seq), trace.entry_seqs);
  assert.deepEqual(turnsOf(live).map((turn) => turn.seq), trace.execution_seqs);
  const turns = turnsOf(live);
  const late = turns[0].items[0];
  assert.equal(late.type, "steer");
  if (late.type === "steer") {
    assert.equal(late.parent_message_id, turns[0].message_id);
    assert.equal(late.accepted_at, trace.events[13].ts);
    assert.equal(late.read_at, trace.events[12].ts);
    assert.equal(late.from?.kind, "agent");
  }
  const old = turns[1].items[0];
  assert.equal(old.type, "steer");
  if (old.type === "steer") assert.equal(old.parent_message_id, null);
  assert.equal(live.messages[3].withdrawn, true);
  assert.equal(live.entries[6].kind, "input_refused");
  assert.equal(live.messages[1].execution_seq, 18);
});

test("active execution outside a page receives deltas without replacing the paging cursor", () => {
  const t = makeTranscript(4, ["active", "queued"]);
  const active = seedTurn(t);
  t.active_turn = active;
  t.entries = [{ ...t.entries[1], seq: 3 }];
  t.messages[1].accepted_seq = 3;
  t.has_more = true;
  const event = { seq: 5, ts: timestamp, type: "agent.output", id: "out", schema: 1, data: { id: t.agent.id, stream: "text", text: "delta" } } satisfies HubEvent;
  const next = applyEvent(t, event);
  assert.equal(next.entries[0].seq, t.entries[0].seq);
  assert.deepEqual(next.active_turn?.items, [{ type: "output", stream: "text", text: "delta" }]);
});

test("live GET delivery outranks conflicting replay; historical missing pending requires recovery", () => {
  const snapshot = makeTranscript(5, ["m1", "m2"]);
  snapshot.pending = ["m2"];
  snapshot.delivery = { state: "turn", queued: 1 };
  const older = { seq: 6, id: "delivery", schema: 1, ts: timestamp, type: "agent.delivery_changed", data: { id: snapshot.agent.id, delivery: { state: "turn", queued: 2 }, pending: ["m1", "m2"] } } satisfies HubEvent;
  const legacy = { ...older, seq: 7, data: { id: snapshot.agent.id, delivery: { state: "idle", queued: 0 } } } satisfies HubEvent;
  assert.equal(applyTranscriptEvent(snapshot, legacy).gap, true);
  const reconciled = reconcileTranscriptWithBuffer(snapshot, [older, legacy], applyEvent, true);
  assert.deepEqual(reconciled.pending, ["m2"]);
  assert.deepEqual(reconciled.delivery, snapshot.delivery);
  assert.equal(reconciled.last_seq, 7);
});
