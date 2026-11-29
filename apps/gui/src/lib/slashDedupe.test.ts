import assert from "node:assert/strict";
import { test } from "node:test";
import { dedupeGroups } from "./slashDedupe.ts";

type Cmd = { key: string; name: string };

test("a command whose key repeats is kept once, where it first appears", () => {
  const groups = [
    { key: "crossagents", label: "CrossAgents 指令", commands: [{ key: "compact", name: "compact" }] },
    {
      key: "agent",
      label: "agent 自带",
      commands: [
        { key: "agent/deploy", name: "deploy" },
        { key: "agent/deploy", name: "deploy" },
        { key: "agent/notes", name: "notes" },
      ],
    },
  ];
  const out = dedupeGroups(groups);
  assert.deepEqual(
    out.map((g) => g.commands.map((c: Cmd) => c.key)),
    [["compact"], ["agent/deploy", "agent/notes"]],
  );
});

test("a repeat in an earlier group is dropped from a later one", () => {
  const groups = [
    { key: "a", label: "A", commands: [{ key: "x", name: "x" }] },
    { key: "b", label: "B", commands: [{ key: "x", name: "x" }, { key: "y", name: "y" }] },
  ];
  assert.deepEqual(
    dedupeGroups(groups).map((g) => g.commands.map((c: Cmd) => c.key)),
    [["x"], ["y"]],
  );
});

test("groups keep their labels and order even when emptied", () => {
  const groups = [
    { key: "a", label: "A", commands: [{ key: "x", name: "x" }] },
    { key: "b", label: "B", commands: [{ key: "x", name: "x" }] },
  ];
  const out = dedupeGroups(groups);
  assert.deepEqual(out.map((g) => [g.key, g.label]), [["a", "A"], ["b", "B"]]);
  assert.deepEqual(out[1].commands, []);
});

test("the input is left as it was", () => {
  const groups = [{ key: "a", label: "A", commands: [{ key: "x", name: "x" }, { key: "x", name: "x" }] }];
  const before = JSON.stringify(groups);
  dedupeGroups(groups);
  assert.equal(JSON.stringify(groups), before);
});

test("nothing repeated comes back as it went in", () => {
  const groups = [{ key: "a", label: "A", commands: [{ key: "x", name: "x" }, { key: "y", name: "y" }] }];
  assert.deepEqual(dedupeGroups(groups), groups);
});
