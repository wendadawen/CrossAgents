import assert from "node:assert/strict";
import { test } from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { agentSessionTitle, sessionTitleChange, sessionTitleText, workSessionTitle, type SessionTitle } from "./sessionTitle.ts";
import { saveSessionTitle } from "../state/sessionTitle.ts";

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
  const originalFetch = globalThis.fetch;
  let reject = false;
  globalThis.fetch = async (input, init) => {
    calls.push([String(input), init?.method, JSON.parse(String(init?.body))]);
    return reject ? new Response("rejected", { status: 400 }) : new Response("{}");
  };
  try {
    await saveSessionTitle(solo, "新主题");
    await saveSessionTitle(solo, " ");
    await saveSessionTitle(member, "Mira");
    await saveSessionTitle(work, "新团队");
    await saveSessionTitle(work, " ");
    await saveSessionTitle(member, "Luna");
    assert.deepEqual(calls, [
      ["/v1/agents/solo/topic", "POST", { topic: "新主题" }],
      ["/v1/agents/solo/topic", "POST", { topic: null }],
      ["/v1/agents/member/name", "POST", { name: "Mira" }],
      ["/v1/works/work/title", "POST", { title: "新团队" }],
    ]);
    reject = true;
    await assert.rejects(saveSessionTitle(solo, "新主题"), /rejected/);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("the title mutation adapter is the only production caller of the title endpoints", () => {
  const src = new URL("../", import.meta.url);
  const files = readdirSync(src, { recursive: true, encoding: "utf8" }).map(path => path.replaceAll("\\", "/"));
  const directWrites = files.filter(path => /\.tsx?$/.test(path) && !path.endsWith(".test.ts"))
    .filter(path => /\bapi\.(?:renameAgent|renameWork|setTopic)\s*\(/.test(readFileSync(new URL(path, src), "utf8")));
  assert.deepEqual(directWrites, ["state/sessionTitle.ts"]);
});
