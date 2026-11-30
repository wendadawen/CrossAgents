import assert from "node:assert/strict";
import { test } from "node:test";

import { agentStateWord, answerOf, contextLevel, inConversation, inNextUp, inQueue, isNotice, isPerson, questionsFrom, sentByPerson, tokenCount, typedByPerson, waitingNotice, keepEarlier, withEarlier, withoutWithdrawn } from "./conversation.ts";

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

test("a withdrawn message leaves the conversation", () => {
  const turns = [turn("a", { kind: "human" }, true), turn("b", { kind: "human" }), turn("c", { kind: "human" })];
  assert.deepEqual(
    withoutWithdrawn(turns, "b").map((t) => t.message_id),
    ["a", "c"],
  );
});

test("a turn that already started is not taken out by a withdraw event", () => {
  const turns = [turn("a", { kind: "human" }, true)];
  assert.deepEqual(withoutWithdrawn(turns, "a"), turns);
});

test("withdrawing an unknown message changes nothing", () => {
  const turns = [turn("a", { kind: "human" })];
  assert.deepEqual(withoutWithdrawn(turns, "zzz"), turns);
});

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
  assert.equal(waitingNotice(waiting), false);
});

test("a system notice never waits in 排队: it is the notice line until it starts, then the conversation's", () => {
  const notice = turn("n", { kind: "notice" });
  assert.equal(isNotice(notice.from), true);
  assert.equal(inQueue(notice), false);
  assert.equal(waitingNotice(notice), true);
  assert.equal(inConversation(notice), false);
  const read = { ...notice, started_at: "2026-11-29T10:00:00Z" };
  assert.equal(waitingNotice(read), false);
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

const ids = (turns: { message_id: string }[]) => turns.map((t) => t.message_id).join(",");
const t = (message_id: string) => ({ message_id });

test("an earlier page goes in front of the turns, without repeating one already there", () => {
  assert.equal(ids(withEarlier([t("c"), t("d")], [t("a"), t("b"), t("c")])), "a,b,c,d");
  const turns = [t("c")];
  assert.equal(withEarlier(turns, []), turns, "nothing earlier: the same array");
  assert.equal(withEarlier(turns, [t("c")]), turns);
});

test("a reloaded last page keeps the earlier turns the person scrolled up to", () => {
  const current = { turns: [t("a"), t("b"), t("c"), t("d")], has_more: false };
  const incoming = { turns: [t("c"), t("d"), t("e")], has_more: true, total_turns: 5 };
  const kept = keepEarlier(current, incoming);
  assert.equal(ids(kept.turns), "a,b,c,d,e");
  assert.equal(kept.has_more, false, "what is still earlier is what the kept turns say");
  assert.equal(kept.total_turns, 5);
});

test("a reloaded page that does not meet the turns, or holds them all, is taken as it is", () => {
  const current = { turns: [t("a"), t("b")], has_more: true };
  const gap = { turns: [t("x"), t("y")], has_more: true };
  assert.equal(keepEarlier(current, gap), gap);
  const all = { turns: [t("a"), t("b"), t("c")], has_more: false };
  assert.equal(keepEarlier(current, all), all);
  assert.equal(keepEarlier(undefined, gap), gap);
  const same = { turns: [t("a"), t("b"), t("c")], has_more: true };
  assert.equal(keepEarlier(current, same), same, "it starts where the turns start: nothing to keep");
});
