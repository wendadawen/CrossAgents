import assert from "node:assert/strict";
import { test } from "node:test";
import { defaultTeam, nextMember, parseTeam, teamConcurrencyTip, teamLine, teamOffered } from "./team.ts";

test("the default team is two on the Leader's login, on the vendor's Sonnet", () => {
  const team = defaultTeam({ plugin: "claude", model: "claude-opus-5-5", account: "a1" }, ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]);
  assert.equal(team.length, 2);
  for (const m of team) {
    assert.equal(m.plugin, "claude");
    assert.equal(m.account, "a1");
    assert.equal(m.effort, "");
  }
  assert.equal(team[0].model, "claude-sonnet-5-5");
  assert.equal(team[1].model, "claude-sonnet-5-5");
});

test("a member added follows the last one", () => {
  const fallback = { plugin: "claude", model: "m", effort: "" };
  assert.deepEqual(nextMember([], fallback), fallback);
  assert.deepEqual(nextMember([fallback, { plugin: "codex", model: "x", effort: "high" }], fallback), { plugin: "codex", model: "x", effort: "high" });
});

test("a remembered team is read back only whole", () => {
  assert.deepEqual(parseTeam([{ plugin: "claude", model: "m", effort: "low" }]), [{ plugin: "claude", model: "m", effort: "low" }]);
  assert.deepEqual(parseTeam([{ plugin: "claude", model: "m" }]), [{ plugin: "claude", model: "m", effort: "" }]);
  // A teammate's speed tier is remembered too; Standard is not written down.
  assert.deepEqual(parseTeam([{ plugin: "codex", model: "m", effort: "high", speed: "priority" }]), [{ plugin: "codex", model: "m", effort: "high", speed: "priority" }]);
  assert.deepEqual(parseTeam([{ plugin: "codex", model: "m", effort: "", speed: "" }]), [{ plugin: "codex", model: "m", effort: "" }]);
  assert.equal(parseTeam([]), undefined);
  assert.equal(parseTeam([{ plugin: "claude" }]), undefined);
  assert.equal(parseTeam("x"), undefined);
});

test("a team is offered when every model and optional validator pass", () => {
  const offered = [{ name: "claude", models: ["a", "b"] }];
  assert.equal(teamOffered([{ plugin: "claude", model: "a", effort: "" }], offered), true);
  assert.equal(teamOffered([{ plugin: "claude", model: "z", effort: "" }], offered), false);
  assert.equal(
    teamOffered(
      [{ plugin: "claude", model: "a", account: "logged-out", effort: "" }],
      offered,
      (c) => c.account !== "logged-out",
    ),
    false,
  );
});

test("the line under the team", () => {
  assert.equal(teamLine(2), "2 人");
  assert.equal(teamLine(0), "未添加成员");
  assert.equal(teamConcurrencyTip(2), "每位成员同时执行 1 个任务");
  assert.equal(teamConcurrencyTip(0), "未添加成员时，任务由 Leader 副本依次执行");
});
