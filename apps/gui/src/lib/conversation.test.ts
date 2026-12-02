import assert from "node:assert/strict";
import { test } from "node:test";

import { answerOf, inConversation, inNextUp, inQueue, isNotice, isPerson, questionsFrom, sentByPerson, typedByPerson } from "./conversation.ts";
import { agentStateWord, contextLevel, keepEarlier, tokenCount, withEarlier } from "./conversationMeta.ts";

const turn = (id: string, from: { kind: string } | null, started = false) => ({
  message_id: id,
  from,
  started_at: started ? "2026-11-29T10:00:00Z" : null,
  completed_at: null,
});

const answer = {
  kind: "answer" as const,
  question_id: "q1",
  question: "需要在内置浏览器里登录 OA",
  answer: "已登录",
};

test("the person's own and answered messages stay in the conversation before they start", () => {
  assert.equal(inConversation(turn("a", { kind: "human" })), true);
  assert.equal(inConversation(turn("b", null)), true);
  assert.equal(inConversation(turn("c", answer)), true);
  assert.equal(inNextUp(turn("c", answer)), false);
});

test("an orchestration message waits in 接下来 until it starts", () => {
  const waiting = turn("a", { kind: "orchestrator" });
  assert.equal(inConversation(waiting), false);
  assert.equal(inNextUp(waiting), true);
  assert.equal(inConversation({ ...waiting, started_at: "2026-11-29T10:00:00Z" }), true);
  assert.equal(inNextUp({ ...waiting, started_at: "2026-11-29T10:00:00Z" }), false);
  assert.equal(inQueue(waiting), true);
});

test("a system notice never waits in 排队: it is the conversation's once it starts", () => {
  const notice = turn("n", { kind: "notice" });
  assert.equal(isNotice(notice.from), true);
  assert.equal(inQueue(notice), false);
  assert.equal(inConversation(notice), false);
  const read = { ...notice, started_at: "2026-11-29T10:00:00Z" };
  assert.equal(inQueue(read), false);
  assert.equal(inConversation(read), true);
  // The person's own messages are not notices, and neither is a teammate's.
  assert.equal(isNotice({ kind: "human" }), false);
  assert.equal(isNotice({ kind: "agent" }), false);
  assert.equal(isNotice(null), false);
});

test("an answer is the person's, but not words they typed", () => {
  assert.equal(sentByPerson(answer), true);
  assert.equal(typedByPerson(answer), false);
  assert.equal(typedByPerson({ kind: "human" }), true);
  assert.equal(typedByPerson(undefined), true);
  assert.equal(sentByPerson({ kind: "agent" }), false);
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
  assert.equal(isPerson({ kind: "agent" }), false);
  assert.equal(isPerson({ kind: "orchestrator" }), false);
  assert.equal(isPerson({ kind: "notice" }), false);
});

type FakeEntry = { kind: "turn"; message_id: string; seq: number };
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
