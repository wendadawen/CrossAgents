import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveTurnNotice, type NoticeAgent, type NoticeWork } from "./notify.ts";

const solo: NoticeAgent = { id: "solo", name: "chat-model", topic: " 写周报 ", session_domain: "solo", team_work_id: null, now: null };
const member: NoticeAgent = { id: "member", name: "Lyra", topic: "A member transcript", session_domain: "team", team_work_id: "work", now: null };
const work: NoticeWork = { id: "work", title: "CrossAgents 发布" };
const lookup = (agent?: NoticeAgent, team?: NoticeWork) => ({
  agent: async () => agent,
  work: async (id: string) => team?.id === id ? team : undefined,
});

test("solo notices share the conversation title, even if a former claim exists", async () => {
  assert.deepEqual(await resolveTurnNotice(solo.id, "end_turn", lookup(solo)), { title: "写周报", body: "回复完了", agentId: solo.id });
  assert.equal((await resolveTurnNotice(solo.id, "end_turn", lookup({ ...solo, topic: null })))?.title, "新对话");
  const claim = { kind: "working" as const, run_id: "old-run", run_title: "Old team", task_key: "old-task" };
  assert.equal((await resolveTurnNotice(solo.id, "end_turn", lookup({ ...solo, now: claim }, work)))?.title, "写周报");
});

test("owned team members, including idle or departed members, use the actual Work and agent name", async () => {
  assert.deepEqual(await resolveTurnNotice(member.id, "end_turn", lookup(member, work)), {
    title: "CrossAgents 发布 · Lyra", body: "回复完了", agentId: member.id,
  });
  const lead = { ...member, id: "lead", name: "Maya" };
  assert.deepEqual(await resolveTurnNotice(lead.id, "end_turn", lookup(lead, work)), {
    title: "CrossAgents 发布 · Maya", body: "回复完了", agentId: lead.id,
  });
});

test("active claim gives role context but a completed turn never says the task or Work completed", async () => {
  for (const [kind, label] of [["lead", "Leader"], ["working", "执行"], ["reviewing", "审核"]] as const) {
    const agent = { ...member, now: { kind, run_id: "active", run_title: "Private run", task_key: "private-task" } };
    assert.deepEqual(await resolveTurnNotice(agent.id, "end_turn", lookup(agent, work)), {
      title: "CrossAgents 发布 · Lyra", body: `${label} · 回复完了`, agentId: agent.id,
    });
  }
});

test("staged team, missing Work, wrong Work, and absent roster never masquerade as a new chat", async () => {
  const staged = { ...member, team_work_id: null };
  for (const source of [lookup(staged, work), lookup(member), lookup(member, { ...work, id: "other" })]) {
    assert.deepEqual(await resolveTurnNotice(member.id, "end_turn", source), { title: "团队 · Lyra", body: "回复完了", agentId: member.id });
  }
  assert.deepEqual(await resolveTurnNotice(member.id, "end_turn", lookup()), { title: "CrossAgents", body: "回复完了", agentId: member.id });
});

test("identity lookup waits for both real roster and owning Work before sending", async () => {
  let releaseAgent!: (value: NoticeAgent) => void;
  let releaseWork!: (value: NoticeWork) => void;
  const pendingAgent = new Promise<NoticeAgent>(resolve => { releaseAgent = resolve; });
  const pendingWork = new Promise<NoticeWork>(resolve => { releaseWork = resolve; });
  let workId: string | undefined;
  let sent = false;
  const notice = resolveTurnNotice(member.id, "end_turn", {
    agent: () => pendingAgent,
    work: id => { workId = id; return pendingWork; },
  }).then(value => { sent = true; return value; });
  await Promise.resolve();
  assert.equal(sent, false);
  assert.equal(workId, undefined);
  releaseAgent(member);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(sent, false);
  releaseWork(work);
  assert.equal((await notice)?.title, "CrossAgents 发布 · Lyra");
  assert.equal(workId, work.id);
});

test("unavailable identity is neutral and preserves the real turn outcome and click target", async () => {
  const fail = async () => { throw new Error("Not available"); };
  assert.deepEqual(await resolveTurnNotice(member.id, "error", { agent: fail, work: fail }), {
    title: "CrossAgents", body: "出错了，需要你看一下", agentId: member.id,
  });
  assert.deepEqual(await resolveTurnNotice(member.id, "refusal", { agent: async () => member, work: fail }), {
    title: "团队 · Lyra", body: "回复被拒绝", agentId: member.id,
  });
});

test("stop reasons preserve cancellation, failure, interruption, refusal and response limits", async () => {
  const source = lookup(member, work);
  for (const [reason, body] of [["error", "出错了，需要你看一下"], ["interrupted", "回复已中断"], ["refusal", "回复被拒绝"], ["max_tokens", "已达到回复长度上限"], ["max_turn_requests", "已达到本轮请求上限"]] as const) {
    assert.equal((await resolveTurnNotice(member.id, reason, source))?.body, body);
  }
  const unexpectedLookup = async () => assert.fail("cancelled turns need no lookup or notice");
  assert.equal(await resolveTurnNotice(member.id, "cancelled", { agent: unexpectedLookup, work: unexpectedLookup }), undefined);
});
