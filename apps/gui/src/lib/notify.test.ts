import assert from "node:assert/strict";
import { test } from "node:test";
import { noticeName, noticeText, noticeWho, type NoticeRun } from "./notify.ts";

const task = (key: string, assignee: string | null, status = "passed", updated_at = "2026-11-30T01:00:00Z") => ({
  key,
  assignee,
  reviewer: null,
  status,
  updated_at,
});
const run = (planner: string, status: string, created_at: string, tasks: NoticeRun["tasks"] = []): NoticeRun => ({
  run: { planner, status, created_at },
  tasks,
});

test("the planner of a round is its Leader; its latest round says whether the round is done", () => {
  const runs = [run("lead", "completed", "2026-11-29T00:00:00Z"), run("lead", "running", "2026-11-30T00:00:00Z")];
  assert.deepEqual(noticeWho("lead", { name: "Ada", role: "worker" }, runs), { kind: "leader", roundDone: false });
  assert.deepEqual(noticeWho("lead", { name: "Ada", role: "worker" }, [runs[0]]), { kind: "leader", roundDone: true });
  // An agent made to plan, with no round in sight yet, is still a Leader.
  assert.deepEqual(noticeWho("p", { name: "P", role: "planner" }, []), { kind: "leader", roundDone: false });
});

test("a session a task went to is a teammate on that task, the live one first", () => {
  const runs = [
    run("lead", "running", "2026-11-30T00:00:00Z", [
      task("old", "w1", "passed", "2026-11-30T03:00:00Z"),
      task("now", "w1", "running", "2026-11-30T02:00:00Z"),
      task("other", "w2"),
    ]),
  ];
  assert.deepEqual(noticeWho("w1", { name: "W1", role: "worker" }, runs), { kind: "teammate", task: "now" });
  assert.deepEqual(noticeWho("w2", { name: "W2", role: "worker" }, runs), { kind: "teammate", task: "other" });
  // Without a live one, the task it touched last.
  const ended = [run("lead", "completed", "2026-11-30T00:00:00Z", [task("a", "w1", "passed", "2026-11-30T01:00:00Z"), task("b", "w1", "failed", "2026-11-30T02:00:00Z")])];
  assert.deepEqual(noticeWho("w1", { name: "W1", role: "worker" }, ended), { kind: "teammate", task: "b" });
  // A reviewer is a teammate even when its task is out of sight.
  assert.deepEqual(noticeWho("r", { name: "R", role: "reviewer" }, []), { kind: "teammate" });
});

test("an execution session is a teammate under its template's name, its task key said once", () => {
  const exec = { name: "lyra-gui-notify-3", role: "worker", session_of: { id: "t1", name: "Lyra", task_key: "gui-notify" } };
  const who = noticeWho("e1", exec, []);
  assert.deepEqual(who, { kind: "teammate", task: "gui-notify" });
  assert.equal(noticeName(exec, "e1"), "Lyra");
  assert.deepEqual(noticeText(noticeName(exec, "e1"), who, "end_turn"), { title: "队员 · Lyra", body: "#gui-notify 跑完了" });
  // Without a task key it is still a teammate, by the template's name.
  const loose = { name: "x", session_of: { id: "t1", name: "Lyra", task_key: null } };
  assert.deepEqual(noticeWho("e2", loose, []), { kind: "teammate" });
  // Anyone else goes by their own name; an agent not loaded yet by its id's start.
  assert.equal(noticeName({ name: "Ada" }, "a1"), "Ada");
  assert.equal(noticeName(undefined, "0123456789"), "01234567");
});

test("anyone else is a one-person chat", () => {
  assert.deepEqual(noticeWho("chat", { name: "聊天", role: "worker" }, [run("lead", "running", "2026-11-30T00:00:00Z", [task("x", "w1")])]), { kind: "solo" });
  assert.deepEqual(noticeWho("chat", undefined, []), { kind: "solo" });
});

test("a teammate is its own name; a one-person chat is its topic, else 新对话", () => {
  const lyra = { name: "Lyra", role: "worker" };
  const runs = [run("lead", "running", "2026-11-30T00:00:00Z", [task("gui", "lyra", "running")])];
  const who = noticeWho("lyra", lyra, runs);
  assert.equal(noticeName(lyra, "lyra", who), "Lyra");
  assert.deepEqual(noticeText(noticeName(lyra, "lyra", who), who, "end_turn"), { title: "队员 · Lyra", body: "#gui 跑完了" });
  const solo = { kind: "solo" } as const;
  assert.equal(noticeName({ name: "chat-sonnet-4-5", topic: " 写周报 " }, "c", solo), "写周报");
  assert.equal(noticeName({ name: "chat-sonnet-4-5", topic: null }, "c", solo), "新对话");
  assert.equal(noticeName(undefined, "c", solo), "新对话");
});

test("the notice names who finished and how", () => {
  assert.deepEqual(noticeText("Yara", { kind: "leader", roundDone: true }, "end_turn"), { title: "Leader · Yara", body: "这一轮做完了" });
  assert.deepEqual(noticeText("Yara", { kind: "leader", roundDone: false }, "end_turn"), { title: "Leader · Yara", body: "回复完了" });
  assert.deepEqual(noticeText("Orion", { kind: "teammate", task: "auth" }, "end_turn"), { title: "队员 · Orion", body: "#auth 跑完了" });
  assert.deepEqual(noticeText("Orion", { kind: "teammate" }, "max_tokens"), { title: "队员 · Orion", body: "跑完了" });
  assert.deepEqual(noticeText("聊天", { kind: "solo" }, "end_turn"), { title: "聊天", body: "回复完了" });
});

test("a turn in trouble asks the person to look; one they cancelled says nothing", () => {
  for (const reason of ["error", "interrupted", "refusal"]) {
    assert.equal(noticeText("Yara", { kind: "leader", roundDone: true }, reason)?.body, "出错了，需要你看一下");
    assert.equal(noticeText("Orion", { kind: "teammate", task: "a" }, reason)?.title, "队员 · Orion");
  }
  assert.equal(noticeText("Yara", { kind: "solo" }, "cancelled"), undefined);
});
