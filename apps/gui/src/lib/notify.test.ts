import assert from "node:assert/strict";
import { test } from "node:test";
import type { RosterEntry } from "@bindings/RosterEntry";
import { createNoticeLookup, resolveTurnNotice, type NoticeAgent, type NoticeWork } from "./notify.ts";

type FixtureAgent = NoticeAgent & Pick<RosterEntry, "now" | "topic">;
const solo: FixtureAgent = { id: "solo", name: "chat-model", topic: " 写周报 ", session_domain: "solo", team_work_id: null, now: null };
const member: FixtureAgent = { id: "member", name: "Lyra", topic: "A member transcript", session_domain: "team", team_work_id: "work", now: null };
const lead: FixtureAgent = { ...member, id: "lead", name: "Maya" };
const work: NoticeWork = { id: "work", title: "CrossAgents 发布", lead: lead.id };
const lookup = (agent?: FixtureAgent, team?: NoticeWork) => ({
  agent: async () => agent,
  work: async (id: string) => team?.id === id ? team : undefined,
});

test("only the owning Work's Leader produces a turn-completion notice", async () => {
  assert.deepEqual(await resolveTurnNotice(lead.id, "end_turn", lookup(lead, work)), {
    title: "CrossAgents 发布 · Maya", body: "回复完了", agentId: lead.id, workId: work.id,
  });
  assert.equal(await resolveTurnNotice(member.id, "end_turn", lookup(member, work)), undefined);
  assert.equal(await resolveTurnNotice(solo.id, "end_turn", lookup(solo)), undefined);
});

test("running worker, reviewer, and other run leads are not the owning Work Leader", async () => {
  for (const kind of ["working", "reviewing", "lead"] as const) {
    const now = { kind, run_id: "active", run_title: "Private run", task_key: "private-task" };
    const agent = { ...member, now };
    assert.equal(await resolveTurnNotice(agent.id, "end_turn", lookup(agent, work)), undefined);
    // Current Work leadership is authoritative even when the agent has another role or no claim.
    assert.deepEqual(await resolveTurnNotice(lead.id, "end_turn", lookup({ ...lead, now }, work)), {
      title: "CrossAgents 发布 · Maya", body: "回复完了", agentId: lead.id, workId: work.id,
    });
  }
});

test("staged, missing, mismatched or unconfirmed Leader identities never send notices", async () => {
  const staged = { ...lead, team_work_id: null };
  for (const source of [lookup(staged, work), lookup(lead), lookup(lead, { ...work, id: "other" }), lookup(lead, { ...work, lead: member.id }), lookup(member, work), lookup()]) {
    assert.equal(await resolveTurnNotice(lead.id, "end_turn", source), undefined);
  }
});

test("identity lookup waits for both real roster and owning Work before sending a Leader notice", async () => {
  let releaseAgent!: (value: FixtureAgent) => void;
  let releaseWork!: (value: NoticeWork) => void;
  const pendingAgent = new Promise<FixtureAgent>(resolve => { releaseAgent = resolve; });
  const pendingWork = new Promise<NoticeWork>(resolve => { releaseWork = resolve; });
  let workId: string | undefined;
  let sent = false;
  const notice = resolveTurnNotice(lead.id, "end_turn", {
    agent: () => pendingAgent,
    work: id => { workId = id; return pendingWork; },
  }).then(value => { sent = true; return value; });
  await Promise.resolve();
  assert.equal(sent, false);
  assert.equal(workId, undefined);
  releaseAgent(lead);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(sent, false);
  releaseWork(work);
  assert.equal((await notice)?.title, "CrossAgents 发布 · Maya");
  assert.equal(workId, work.id);
});

test("failed identity reads never send an unconfirmed Leader notice", async () => {
  const fail = async () => { throw new Error("Not available"); };
  assert.equal(await resolveTurnNotice(lead.id, "error", { agent: fail, work: fail }), undefined);
  assert.equal(await resolveTurnNotice(lead.id, "refusal", { agent: async () => lead, work: fail }), undefined);
});

test("a completion burst shares fresh roster and Work reads within one host scope", async () => {
  let rosterReads = 0;
  let workReads = 0;
  const reviewer = { ...member, id: "reviewer" };
  const readAgents = async () => { rosterReads++; return [lead, member, reviewer, solo]; };
  const readWorks = async () => { workReads++; return [work]; };
  const batch = createNoticeLookup(readAgents, readWorks, () => true);
  const notices = await Promise.all([member, reviewer, solo, lead].map(agent => resolveTurnNotice(agent.id, "end_turn", batch)));
  assert.deepEqual(notices.map(notice => notice?.agentId), [undefined, undefined, undefined, lead.id]);
  assert.equal(rosterReads, 1);
  assert.equal(workReads, 1);

  const nextBatch = createNoticeLookup(readAgents, async () => [{ ...work, lead: member.id }], () => true);
  assert.equal(await resolveTurnNotice(lead.id, "end_turn", nextBatch), undefined);
  assert.equal(rosterReads, 2);
});

test("identity reads cannot complete a notice after changing host or connection epoch", async () => {
  let activeHost = "host-a";
  let epoch = 1;
  const scope = (host: string, generation: number) => () => activeHost === host && epoch === generation;
  let releaseRoster!: (agents: NoticeAgent[]) => void;
  const pendingRoster = new Promise<NoticeAgent[]>(resolve => { releaseRoster = resolve; });
  const old = createNoticeLookup(() => pendingRoster, async () => assert.fail("old host must not read Work on new host"), scope(activeHost, epoch));
  const oldNotice = resolveTurnNotice(lead.id, "end_turn", old);
  activeHost = "host-b";
  epoch++;
  releaseRoster([lead]);
  assert.equal(await oldNotice, undefined);

  let releaseWork!: (works: NoticeWork[]) => void;
  let startedWork!: () => void;
  const workStarted = new Promise<void>(resolve => { startedWork = resolve; });
  const pendingWork = new Promise<NoticeWork[]>(resolve => { releaseWork = resolve; });
  const duringWork = createNoticeLookup(async () => [lead], () => { startedWork(); return pendingWork; }, scope(activeHost, epoch));
  const waiting = resolveTurnNotice(lead.id, "end_turn", duringWork);
  await workStarted;
  // A reconnect on the same host also invalidates its outstanding identity reads.
  epoch++;
  releaseWork([work]);
  assert.equal(await waiting, undefined);
  const newHost = createNoticeLookup(async () => [lead], async () => [{ ...work, title: "Other host" }], scope(activeHost, epoch));
  assert.equal((await resolveTurnNotice(lead.id, "end_turn", newHost))?.title, "Other host · Maya");
});

test("stop reasons preserve actual Leader outcomes; non-Leaders and cancellation remain silent", async () => {
  const source = lookup(lead, work);
  for (const [reason, body] of [["end_turn", "回复完了"], ["error", "出错了，需要你看一下"], ["interrupted", "回复已中断"], ["refusal", "回复被拒绝"], ["max_tokens", "已达到回复长度上限"], ["max_turn_requests", "已达到本轮请求上限"]] as const) {
    assert.equal((await resolveTurnNotice(lead.id, reason, source))?.body, body);
    assert.equal(await resolveTurnNotice(member.id, reason, lookup(member, work)), undefined);
    assert.equal(await resolveTurnNotice(solo.id, reason, lookup(solo)), undefined);
  }
  const unexpectedLookup = async () => assert.fail("cancelled turns need no lookup or notice");
  assert.equal(await resolveTurnNotice(lead.id, "cancelled", { agent: unexpectedLookup, work: unexpectedLookup }), undefined);
});
