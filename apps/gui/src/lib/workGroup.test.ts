import assert from "node:assert/strict";
import { test } from "node:test";
import { chatTitleOf, conversationName, goesByName, workGroupMembers } from "./workGroup.ts";

const runs = [
  {
    run: { planner: "lead", config: { team: ["lyra", "rex"] } },
    tasks: [{ assignee: "mia", reviewer: null, worker_template: "lyra", reviewer_template: null }],
  },
];

test("a work group's Leaders, teams and the people on its tasks go by their names", () => {
  const members = workGroupMembers([{ lead: "ada" }], runs);
  assert.deepEqual([...members].sort(), ["ada", "lead", "lyra", "mia", "rex"]);
  assert.equal(goesByName({ id: "lyra" }, members), true);
  assert.equal(goesByName({ id: "x", role: "reviewer" }, members), true);
  assert.equal(goesByName({ id: "x", config: { spawned_by_agent: "ada" } }, members), true);
  assert.equal(goesByName({ id: "chat", role: "worker", config: {} }, members), false);
});

test("a one-person conversation is its topic, else 新对话", () => {
  const members = workGroupMembers([], runs);
  assert.equal(chatTitleOf({ topic: "  修登录页 " }), "修登录页");
  assert.equal(chatTitleOf({ topic: null }), "新对话");
  assert.equal(conversationName({ id: "chat", name: "chat-sonnet", topic: "" }, members), "新对话");
  assert.equal(conversationName({ id: "chat", name: "chat-sonnet", topic: "写周报" }, members), "写周报");
  assert.equal(conversationName({ id: "lyra", name: "Lyra", topic: null }, members), "Lyra");
});
