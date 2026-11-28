import assert from "node:assert/strict";
import { test } from "node:test";
import type { Event as HubEvent } from "@bindings/Event";
import type { Transcript } from "@bindings/Transcript";
import {
  reconcileTranscriptWithBuffer,
  shouldAcceptTranscriptResponse,
  transcriptContainsMessage,
} from "./sessionState.ts";

const makeTranscript = (lastSeq: number, messageIds: string[] = []): Transcript =>
  ({
    agent: { id: "agent-1", name: "Nova" },
    driver: "codex",
    capabilities: null,
    delivery: { state: "idle", queued: 0 },
    turns: messageIds.map((message_id) => ({
      message_id,
      input: "hi",
      from: null,
      sent_at: "2026-11-28T00:00:00Z",
      started_at: null,
      completed_at: null,
      stop_reason: null,
      items: [],
    })),
    usage: null,
    switches: [],
    last_seq: lastSeq,
  }) as unknown as Transcript;

const inputEvent = (seq: number, messageId: string): HubEvent =>
  ({
    seq,
    id: `ev-${seq}`,
    ts: "2026-11-28T00:00:01Z",
    schema: 1,
    type: "agent.input",
    data: { id: "agent-1", message_id: messageId, text: "hi", queued: false },
  }) as unknown as HubEvent;

test("reconcileTranscriptWithBuffer replays in-flight SSE events newer than snapshot", () => {
  const snapshot = makeTranscript(10, []);
  const buffered = [inputEvent(9, "m-old"), inputEvent(12, "m-2"), inputEvent(11, "m-1")];
  const next = reconcileTranscriptWithBuffer(snapshot, buffered, (t, e) => {
    if (e.type !== "agent.input") return t;
    return {
      ...t,
      turns: [...t.turns, makeTranscript(e.seq, [e.data.message_id]).turns[0]],
      last_seq: e.seq,
    };
  });
  assert.deepEqual(
    next.turns.map((x) => x.message_id),
    ["m-1", "m-2"],
  );
  assert.equal(next.last_seq, 12);
});

test("shouldAcceptTranscriptResponse lets forced reconnect reloads win while blocking stale generations", () => {
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 1,
      applied: 2,
      force: true,
      current: makeTranscript(20),
      incoming: makeTranscript(25),
    }),
    false,
  );
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 3,
      applied: 2,
      force: true,
      current: makeTranscript(50),
      incoming: makeTranscript(45),
    }),
    true,
  );
  assert.equal(
    shouldAcceptTranscriptResponse({
      mine: 3,
      applied: 2,
      force: false,
      current: makeTranscript(50),
      incoming: makeTranscript(45),
    }),
    false,
  );
});

test("transcriptContainsMessage detects turns and steered messages", () => {
  const t = makeTranscript(5, ["m1"]);
  t.turns[0].items.push({ type: "steer", message_id: "m-steer", text: "now", read: false });
  assert.equal(transcriptContainsMessage(t, "m1"), true);
  assert.equal(transcriptContainsMessage(t, "m-steer"), true);
  assert.equal(transcriptContainsMessage(t, "missing"), false);
});
