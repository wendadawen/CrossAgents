import assert from "node:assert/strict";
import { test } from "node:test";
import { queueSourceLabel } from "./queueSource.ts";

const agents = [{ id: "a1", name: "Rex" }];

test("the person's own message gets no label", () => {
  assert.equal(queueSourceLabel({ kind: "human" }, agents), undefined);
  assert.equal(queueSourceLabel(null, agents), undefined);
  assert.equal(queueSourceLabel({ kind: "answer", question_id: "q", question: "?", answer: "好" }, agents), undefined);
});

test("the orchestrator and the hub read 系统", () => {
  assert.equal(queueSourceLabel({ kind: "orchestrator", run_id: "r1" }, agents), "系统");
  assert.equal(queueSourceLabel({ kind: "notice" }, agents), "系统");
});

test("another agent reads with its name, or 队友 when unknown", () => {
  assert.equal(queueSourceLabel({ kind: "agent", agent_id: "a1" }, agents), "Rex");
  assert.equal(queueSourceLabel({ kind: "agent", agent_id: "gone" }, agents), "队友");
});
