import type { Agent } from "@bindings/Agent";
import type { AgentExecutionResponse } from "@bindings/AgentExecutionResponse";
import type { AgentId } from "@bindings/AgentId";
import type { Capabilities } from "@bindings/Capabilities";
import type { ListAgentsResponse } from "@bindings/ListAgentsResponse";
import type { ListRunsResponse } from "@bindings/ListRunsResponse";
import type { ListWorksResponse } from "@bindings/ListWorksResponse";
import type { RosterEntry } from "@bindings/RosterEntry";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { RunId } from "@bindings/RunId";
import type { Transcript } from "@bindings/Transcript";
import type { Work } from "@bindings/Work";
import type { WorkDetail } from "@bindings/WorkDetail";
import type { WorkId } from "@bindings/WorkId";
import { RENDERING_RECEIPT, RENDERING_TURN, ROUND_STARTED, renderingTurn } from "./transcript-fixture.ts";

type HostDomain = {
  roster: ListAgentsResponse;
  works: ListWorksResponse;
  runs: ListRunsResponse;
  execution: AgentExecutionResponse;
  transcripts: Partial<Record<AgentId, Transcript>>;
  workDetails: Partial<Record<WorkId, WorkDetail>>;
  runDetails: Partial<Record<RunId, RunDetail>>;
};

function makeAgent(id: AgentId, name: string, topic: string | null, cwd: string, now: string, createdAt = now): Agent {
  return {
    id, name, name_source: "chosen", topic, archived_at: null,
    plugin: "claude", driver: null, model: "claude-sonnet-4-5", home: cwd, cwd,
    config: {}, status: "idle", created_at: createdAt, updated_at: now,
  };
}

function rosterAgent(agent: Agent, workId: WorkId | null, lastActivityAt: string | null = null): RosterEntry {
  return {
    ...agent,
    session_domain: workId === null ? "solo" : "team",
    team_work_id: workId,
    last_activity_at: lastActivityAt,
    unguarded: false,
    delivery: { state: "idle", queued: 0 },
    now: null,
  };
}

export function claudeCapabilities(pdf: boolean): Capabilities {
  return {
    streaming: true, interrupt: true, steer: true, mcp: true, multi_session: false,
    resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false,
    set_model: true, structured_diff: false, usage: true, rate_limits: true,
    permission_callback: true, compaction: true,
    attachments: { image: true, pdf, text: true },
  };
}

function transcript(agent: Agent, capabilities: Capabilities, workId: WorkId | undefined, team: AgentId[], entries: Transcript["entries"]): Transcript {
  return {
    agent, driver: "claude-native", capabilities,
    delivery: { state: "idle", queued: 0 },
    entries: entries.flatMap((entry): Transcript["entries"] => entry.kind === "turn" ? [
      { kind: "receipt", seq: RENDERING_RECEIPT.accepted_seq, at: RENDERING_RECEIPT.accepted_at, message_id: entry.message_id }, entry,
    ] : [entry]),
    messages: entries.flatMap((entry) => entry.kind === "turn" ? [{ ...RENDERING_RECEIPT, message_id: entry.message_id }] : []),
    pending: [], active_turn: null, early_steer_reads: [], usage: null, work_id: workId, team, last_seq: RENDERING_TURN.seq,
  };
}

export function proDomain(capabilities: Capabilities, now = new Date().toISOString()): HostDomain {
  const repo = "/Users/dev/pro-repo";
  const solo = makeAgent("a-pro-1", "Pro-Coder", "优化 MacBook Pro 构建链路", repo, now, RENDERING_RECEIPT.accepted_at);
  const title = "多端统一时间线与架构重构专项任务";
  const lead = makeAgent("a-lead-1", "Team-Lead", title, repo, now, ROUND_STARTED.at);
  const worker = makeAgent("a-pro-worker", "Pro-Team-Worker", null, repo, now, ROUND_STARTED.at);
  const work: Work = {
    id: "w-pro-1", title, repo, lead: lead.id, team: [worker.id],
    team_permission: "default", created_at: ROUND_STARTED.at, updated_at: now,
  };
  const run: Run = {
    origin_chat_id: null, work_id: work.id, continuation: null,
    id: "r-pro-1", title: work.title, request: "完成多端同步引擎与团队顶栏统一优化",
    planner: lead.id, status: "running", pending_since: null,
    config: {
      worker: worker.id, reviewer: null, auto_approve: false, max_attempts: 3, team: work.team,
      policy: {
        continuation: null, plan_approval: "auto", land: "auto", human_ask: "allow",
        ask_timeout_minutes: 30, spawn: false, max_agents: 2, spawn_models: null, approvals: "guard",
      },
    },
    repo, base_branch: "main", branch: "ca/r-pro-1",
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" },
    note: null, plan: [], lead_note: null, landed: null, summary: null,
    checks: [], checks_state: null, nothing_to_land: false, created_at: ROUND_STARTED.at, updated_at: now,
  };
  return {
    roster: { agents: [rosterAgent(solo, null, RENDERING_TURN.completed_at), rosterAgent(lead, work.id, RENDERING_TURN.completed_at), rosterAgent(worker, work.id)] },
    works: { works: [work] },
    runs: { runs: [run] },
    execution: { execution: null },
    workDetails: {
      [work.id]: { work, runs: [run], history: [], rounds: [{ run_id: run.id, round: 1, deleted: false, activity: "stalled" }] },
    },
    runDetails: {
      [run.id]: { run, tasks: [], round: 1, activity: "stalled" },
    },
    transcripts: {
      [solo.id]: transcript(solo, capabilities, undefined, [], [
        { kind: "notice", id: "n-startup-1", seq: 11, at: RENDERING_RECEIPT.accepted_at, level: "warning", message: "MCP server startup warning: demo-server timed out" },
        RENDERING_TURN,
      ]),
      [lead.id]: transcript(lead, capabilities, work.id, [worker.id], [ROUND_STARTED, renderingTurn(lead.id, "rendering-team-regression")]),
      [worker.id]: transcript(worker, capabilities, work.id, [lead.id], []),
    },
  };
}

export function airDomain(capabilities: Capabilities, now = new Date().toISOString()): HostDomain {
  const solo = makeAgent("a-air-1", "Air-Designer", "MacBook Air 视觉稿评审", "/Users/dev/air-design", now);
  return {
    roster: { agents: [rosterAgent(solo, null)] },
    works: { works: [] },
    runs: { runs: [] },
    execution: { execution: null },
    workDetails: {},
    runDetails: {},
    transcripts: { [solo.id]: transcript(solo, capabilities, undefined, [], []) },
  };
}
