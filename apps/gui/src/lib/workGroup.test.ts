import assert from "node:assert/strict";
import { test } from "node:test";
import { chatTitleOf, conversationName, goesByName, workGroupMembers, workRouteContext, selectWorkRound } from "./workGroup.ts";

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
  assert.equal(goesByName({ id: "x" }, members), false);
  assert.equal(goesByName({ id: "x" }, members), false);
  assert.equal(goesByName({ id: "chat" }, members), false);
});

test("a one-person conversation is its topic, else 新对话", () => {
  const members = workGroupMembers([], runs);
  assert.equal(chatTitleOf({ topic: "  修登录页 " }), "修登录页");
  assert.equal(chatTitleOf({ topic: null }), "新对话");
  assert.equal(conversationName({ id: "chat", name: "chat-sonnet", topic: "" }, members), "新对话");
  assert.equal(conversationName({ id: "chat", name: "chat-sonnet", topic: "写周报" }, members), "写周报");
  assert.equal(conversationName({ id: "lyra", name: "Lyra", topic: null }, members), "Lyra");
});


test("all team session routes use their persisted work identity, even when focused", () => {
  const agents = [
    { id: "lead", session_domain: "team" as const, team_work_id: "work" },
    { id: "member", session_domain: "team" as const, team_work_id: "work" },
    { id: "solo", session_domain: "solo" as const, team_work_id: null },
  ];
  for (const id of ["lead", "member"]) {
    assert.equal(workRouteContext(["s", id], agents).workId, "work");
    assert.equal(workRouteContext(["s", id, "m", "message"], agents).workId, "work");
    assert.equal(workRouteContext(["s", id, "round", "old"], agents).roundId, "old");
    const segment = workRouteContext(["s", id, "segment", "task", "old"], agents);
    assert.equal(segment.roundId, "old");
    assert.equal(segment.segmentId, "task");
  }
  assert.equal(workRouteContext(["s", "solo", "round", "old"], agents).workId, undefined);
  assert.equal(workRouteContext(["s", "member"], undefined).loading, true);
  assert.deepEqual(workRouteContext(["work", "work", "old"], undefined), { workId: "work", roundId: "old", loading: false });
});

test("round selection follows durable positions and rejects deleted or foreign rounds", () => {
  const work = {
    runs: [{ id: "latest" }, { id: "first" }],
    rounds: [
      { run_id: "latest", round: 3, deleted: false },
      { run_id: "deleted", round: 2, deleted: true },
      { run_id: "first", round: 1, deleted: false },
    ],
  };
  assert.equal(selectWorkRound(work)?.id, "latest");
  assert.equal(selectWorkRound(work, "first")?.id, "first");
  assert.equal(selectWorkRound(work, "deleted"), undefined);
  assert.equal(selectWorkRound(work, "foreign"), undefined);
  assert.equal(selectWorkRound({ runs: [], rounds: [] }), undefined);
});
