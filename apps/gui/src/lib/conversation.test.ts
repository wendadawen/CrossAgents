import assert from "node:assert/strict";
import { test } from "node:test";

import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { MessageSource } from "@bindings/MessageSource";
import { answerOf, inConversation, inNextUp, inQueue, isNotice, isPerson, questionsFrom, sentByPerson, typedByPerson } from "./conversation.ts";
import { agentStateWord, contextLevel, keepEarlier, tokenCount, withEarlier } from "./conversationMeta.ts";

const receipt = (message_id: string, from: MessageSource | null): MessageReceipt => ({
  message_id, from, accepted_seq: 1, accepted_at: "2026-11-29T10:00:00Z", execution_seq: null, input: "hi",
});

const answer = {
  kind: "answer" as const,
  question_id: "q1",
  question: "需要在内置浏览器里登录 OA",
  answer: "已登录",
};

test("all canonical receipts stay in the chronological timeline", () => {
  for (const from of [{ kind: "human" } as const, null, answer, { kind: "notice" } as const, { kind: "agent", agent_id: "peer" } as const]) {
    assert.equal(inConversation(receipt("m", from)), true);
  }
});

test("queue membership follows the supplied pending IDs, regardless of sender or execution", () => {
  const human = receipt("human", { kind: "human" });
  const notice = receipt("notice", { kind: "notice" });
  const peer = receipt("peer", { kind: "agent", agent_id: "other" });
  const pending = [notice.message_id, human.message_id];
  assert.equal(inNextUp(human, pending), true);
  assert.equal(inQueue(notice, pending), true);
  assert.equal(inQueue(peer, pending), false);
  assert.equal(isNotice(notice.from), true);
  assert.equal(inConversation(peer), true);
});

test("an answer is the person's, but not words they typed", () => {
  assert.equal(sentByPerson(answer), true);
  assert.equal(typedByPerson(answer), false);
  assert.equal(typedByPerson({ kind: "human" }), true);
  assert.equal(typedByPerson(undefined), true);
  assert.equal(sentByPerson({ kind: "agent", agent_id: "peer" }), false);
});

test("an answer message reads as the question and the answer, not the text sent to the agent", () => {
  assert.deepEqual(answerOf(answer), { question: "需要在内置浏览器里登录 OA", answer: "已登录" });
  assert.deepEqual(answerOf({ ...answer, defaulted: "跳过" }), { question: "需要在内置浏览器里登录 OA", answer: "已登录", defaulted: "跳过" });
  assert.equal(answerOf({ kind: "human" }), undefined);
  assert.equal(answerOf(null), undefined);
});

test("only this conversation's own questions are shown above its input", () => {
  const items = [
    { id: "1", from: "jasper" },
    { id: "2", from: "yara" },
    { id: "3", from: "jasper" },
  ];
  assert.deepEqual(
    questionsFrom(items, "jasper").map((i) => i.id),
    ["1", "3"],
  );
  assert.deepEqual(questionsFrom(items, "nobody"), []);
  // Without an agent (the home page) every question is listed.
  assert.equal(questionsFrom(items, undefined).length, 3);
});

test("the context ring: a whole percent, orange from 80%, tokens on hover", () => {
  assert.deepEqual(contextLevel({ used: 76_000, size: 200_000 }), { pct: 38, high: false, tokens: "76k / 200k tokens" });
  assert.equal(contextLevel({ used: 160_000, size: 200_000 })?.high, true);
  assert.equal(contextLevel({ used: 157_000, size: 200_000 })?.high, false);
  assert.equal(contextLevel({ used: 300_000, size: 200_000 })?.pct, 100);
  assert.equal(contextLevel({ used: 0, size: 0 }), undefined);
  assert.equal(contextLevel(null), undefined);
  assert.equal(tokenCount(1_200_000), "1.2M");
  assert.equal(tokenCount(12_345), "12.3k");
  assert.equal(tokenCount(950), "950");
});

test("the header's state is one word, and nothing while idle", () => {
  assert.deepEqual(agentStateWord("running"), { word: "在做", tone: "act" });
  assert.deepEqual(agentStateWord("error"), { word: "出错", tone: "back" });
  assert.equal(agentStateWord("idle"), undefined);
  assert.equal(agentStateWord("stopped"), undefined);
});

test("isPerson: the person's words and their answers, and old messages without a sender", () => {
  assert.equal(isPerson({ kind: "human" }), true);
  assert.equal(isPerson(answer), true);
  assert.equal(isPerson(null), true);
  assert.equal(isPerson(undefined), true);
  assert.equal(isPerson({ kind: "agent", agent_id: "peer" }), false);
  assert.equal(isPerson({ kind: "orchestrator", run_id: "run" }), false);
  assert.equal(isPerson({ kind: "notice" }), false);
});

type FakeEntry = { kind: "turn" | "receipt"; message_id: string; seq: number };
const ids = (entries: FakeEntry[]) => entries.map((e) => e.message_id).join(",");
const e = (message_id: string, seq: number): FakeEntry => ({ kind: "turn", message_id, seq });

test("an earlier page goes in front of the entries, without repeating one already there", () => {
  assert.equal(ids(withEarlier([e("c", 3), e("d", 4)], [e("a", 1), e("b", 2), e("c", 3)])), "a,b,c,d");
  const entries = [e("c", 3)];
  assert.equal(withEarlier(entries, []), entries, "nothing earlier: the same array");
  assert.equal(withEarlier(entries, [e("c", 3)]), entries);
});

test("a reloaded last page keeps the earlier entries the person scrolled up to", () => {
  const current = { entries: [e("a", 1), e("b", 2), e("c", 3), e("d", 4)], has_more: false };
  const incoming = { entries: [e("c", 3), e("d", 4), e("e", 5)], has_more: true, total_entries: 5 };
  const kept = keepEarlier(current, incoming);
  assert.equal(ids(kept.entries), "a,b,c,d,e");
  assert.equal(kept.has_more, false, "what is still earlier is what the kept entries say");
  assert.equal(kept.total_entries, 5);
});

test("a reloaded page keeps older scrolled history even across a jump and handles empty/full cleanly", () => {
  const current = { entries: [e("a", 1), e("b", 2)], has_more: true };
  const jumped = { entries: [e("x", 10), e("y", 11)], has_more: true };
  assert.equal(ids(keepEarlier(current, jumped).entries), "a,b,x,y");
  const all = { entries: [e("a", 1), e("b", 2), e("c", 3)], has_more: false };
  assert.equal(keepEarlier(current, all), all);
  assert.equal(keepEarlier(undefined, jumped), jumped);
  const same = { entries: [e("a", 1), e("b", 2), e("c", 3)], has_more: true };
  assert.equal(keepEarlier(current, same), same, "nothing older than incoming[0]: unchanged");
});

test("keepEarlier tolerates legacy or malformed payloads without an entries array", () => {
  const current = { entries: [e("a", 1)], has_more: false };
  const legacyIncoming = { turns: [] } as unknown as { entries: FakeEntry[]; has_more?: boolean };
  assert.equal(keepEarlier(current, legacyIncoming), legacyIncoming);

  const brokenCurrent = {} as unknown as { entries: FakeEntry[]; has_more?: boolean };
  const validIncoming = { entries: [e("b", 2)], has_more: false };
  assert.equal(keepEarlier(brokenCurrent, validIncoming), validIncoming);
});


test("receipt and execution of the same message have independent anchors", () => {
  const accepted: FakeEntry = { kind: "receipt", message_id: "same", seq: 1 };
  const started = e("same", 3);
  assert.deepEqual(withEarlier([started], [accepted]), [accepted, started]);
});
