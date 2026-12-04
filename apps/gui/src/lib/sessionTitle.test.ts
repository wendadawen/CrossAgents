import assert from "node:assert/strict";
import { test } from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { agentSessionTitle, sessionTitleChange, sessionTitleText, saveSessionTitle, workSessionTitle, type SessionTitle } from "./sessionTitle.ts";

const solo: SessionTitle = { kind: "soloTopic", agentId: "solo", value: "旧主题" };
const member: SessionTitle = { kind: "memberName", agentId: "member", value: "Luna" };
const work = workSessionTitle({ id: "work", title: "旧团队" });

test("persisted domain decides the agent title even when a member has a historical topic", () => {
  const agent = { id: "agent", topic: "旧话题", name: "Luna" };
  assert.deepEqual(agentSessionTitle({ ...agent, session_domain: "solo" }), { kind: "soloTopic", agentId: agent.id, value: agent.topic });
  assert.deepEqual(agentSessionTitle({ ...agent, session_domain: "team" }), { kind: "memberName", agentId: agent.id, value: agent.name });
  assert.equal(sessionTitleText(agentSessionTitle({ ...agent, topic: null, session_domain: "solo" })), "新对话");
  assert.equal(agentSessionTitle({ ...agent, topic: null, session_domain: "solo" }).value, "");
  assert.deepEqual(work, { kind: "workTitle", workId: "work", value: "旧团队" });
});

test("only a solo topic supports clearing; an unchanged or equivalent draft is a no-op", () => {
  for (const title of [solo, member, work]) {
    assert.equal(sessionTitleChange(title, ` ${title.value} `), undefined);
    assert.equal(sessionTitleChange(title, "  修改标题  "), "修改标题");
  }
  assert.equal(sessionTitleChange(solo, "   "), "");
  assert.equal(sessionTitleChange({ ...solo, value: "" }, " "), undefined);
  assert.equal(sessionTitleChange(member, " "), undefined);
  assert.equal(sessionTitleChange(work, ""), undefined);
  // The Hub applies its topic-length limit to the saved value.
  const long = "😀".repeat(121);
  assert.equal(sessionTitleChange(solo, long), long);
});

test("the sole mutation adapter routes title changes to the matching domain and preserves failures", async () => {
  const calls: unknown[][] = [];
  const api = {
    setTopic: async (id: string, value: string | null) => calls.push(["topic", id, value]),
    renameAgent: async (id: string, value: string) => calls.push(["name", id, value]),
    renameWork: async (id: string, value: string) => calls.push(["work", id, value]),
  };
  await saveSessionTitle(api, solo, "新主题");
  await saveSessionTitle(api, solo, " ");
  await saveSessionTitle(api, member, "Mira");
  await saveSessionTitle(api, work, "新团队");
  await saveSessionTitle(api, work, " ");
  await saveSessionTitle(api, member, "Luna");
  assert.deepEqual(calls, [["topic", "solo", "新主题"], ["topic", "solo", null], ["name", "member", "Mira"], ["work", "work", "新团队"]]);
  await assert.rejects(saveSessionTitle({ ...api, setTopic: async () => { throw new Error("rejected"); } }, solo, "新主题"), /rejected/);
});

test("the title mutation adapter is the only production caller of the title endpoints", () => {
  const src = new URL("../", import.meta.url);
  const files = readdirSync(src, { recursive: true, encoding: "utf8" }).map(path => path.replaceAll("\\", "/"));
  const directWrites = files.filter(path => /\.tsx?$/.test(path) && !path.endsWith(".test.ts"))
    .filter(path => /\bapi\.(?:renameAgent|renameWork|setTopic)\s*\(/.test(readFileSync(new URL(path, src), "utf8")));
  assert.deepEqual(directWrites, ["lib/sessionTitle.ts"]);
});
