import assert from "node:assert/strict";
import { test } from "node:test";
import { taskQuestionOf } from "./peerQuestion.ts";

test("a member's question to the issuer is recognised by its marker line", () => {
  const text = "旧会话要迁吗？\n\n---\nquestion about task #a (0190-abc)";
  assert.deepEqual(taskQuestionOf(text), { key: "a", taskId: "0190-abc", body: "旧会话要迁吗？" });
});

test("the body keeps its own line breaks and drops only the marker", () => {
  const text = "第一行\n第二行\n\n---\nquestion about task #b2 (t-9)\n";
  assert.deepEqual(taskQuestionOf(text), { key: "b2", taskId: "t-9", body: "第一行\n第二行" });
});

test("ordinary messages, including an orchestrator separator, are not questions", () => {
  assert.equal(taskQuestionOf("普通消息"), undefined);
  assert.equal(taskQuestionOf("run kickoff\n\n---\nrun: abc"), undefined);
  assert.equal(taskQuestionOf("提到了 question about task #a (x) 但不在结尾\n好"), undefined);
});

test("a marker must be the last line of the message", () => {
  assert.equal(taskQuestionOf("问题\n\n---\nquestion about task #a (x)\n后面还有字"), undefined);
});
