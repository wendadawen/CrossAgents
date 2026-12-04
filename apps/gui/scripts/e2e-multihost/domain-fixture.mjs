import { RENDERING_TURN, ROUND_STARTED } from "./transcript-fixture.mjs";

/** @typedef {import("../../../../packages/protocol/bindings/Agent").Agent} Agent */
/** @typedef {import("../../../../packages/protocol/bindings/ListAgentsResponse").ListAgentsResponse["agents"][number]} RosterAgent */

/**
 * @param {string} id
 * @param {string} name
 * @param {string | null} topic
 * @param {string} cwd
 * @param {string} now
 * @param {string} createdAt
 * @returns {Agent}
 */
function makeAgent(id, name, topic, cwd, now, createdAt = now) {
  return {
    id, name, name_source: "chosen", topic, archived_at: null,
    plugin: "claude", driver: null, model: "claude-sonnet-4-5", home: cwd, cwd,
    config: {}, status: "idle", created_at: createdAt, updated_at: now,
  };
}

/**
 * @param {Agent} agent
 * @param {string | null} workId
 * @param {string | null} lastActivityAt
 * @returns {RosterAgent}
 */
function rosterAgent(agent, workId, lastActivityAt = null) {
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

export function proDomain(now = new Date().toISOString()) {
  const repo = "/Users/dev/pro-repo";
  const solo = makeAgent("a-pro-1", "Pro-Coder", "优化 MacBook Pro 构建链路", repo, now, RENDERING_TURN.sent_at);
  const title = "多端统一时间线与架构重构专项任务";
  const lead = makeAgent("a-lead-1", "Team-Lead", title, repo, now, ROUND_STARTED.at);
  const worker = makeAgent("a-pro-worker", "Pro-Team-Worker", null, repo, now, ROUND_STARTED.at);
  /** @type {import("../../../../packages/protocol/bindings/Work").Work} */
  const work = {
    id: "w-pro-1", title, repo, lead: lead.id, team: [worker.id],
    team_permission: "default", created_at: ROUND_STARTED.at, updated_at: now,
  };
  /** @type {import("../../../../packages/protocol/bindings/Run").Run} */
  const run = {
    origin_chat_id: null, work_id: work.id, continuation: null,
    id: "r-pro-1", title: work.title, request: "完成多端同步引擎与团队顶栏统一优化",
    planner: lead.id, status: "running",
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
    agents: [rosterAgent(solo, null, RENDERING_TURN.completed_at), rosterAgent(lead, work.id, RENDERING_TURN.completed_at), rosterAgent(worker, work.id)],
    works: [work],
    runs: [run],
    transcripts: {
      [solo.id]: {
        agent: solo, work_id: null, team: [],
        entries: [
          { kind: "notice", id: "n-startup-1", seq: 11, at: RENDERING_TURN.sent_at, level: "warning", message: "MCP server startup warning: demo-server timed out" },
          RENDERING_TURN,
        ],
      },
      [lead.id]: { agent: lead, work_id: work.id, team: [worker.id], entries: [ROUND_STARTED, { ...RENDERING_TURN, message_id: "rendering-team-regression" }] },
      [worker.id]: { agent: worker, work_id: work.id, team: [lead.id], entries: [] },
    },
  };
}

export function airDomain(now = new Date().toISOString()) {
  const solo = makeAgent("a-air-1", "Air-Designer", "MacBook Air 视觉稿评审", "/Users/dev/air-design", now);
  return {
    agents: [rosterAgent(solo, null)], works: [], runs: [],
    transcripts: { [solo.id]: { agent: solo, work_id: null, team: [], entries: [] } },
  };
}
