import type { Agent } from "@bindings/Agent";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { MessageSource } from "@bindings/MessageSource";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { Run } from "@bindings/Run";
import type { RunStatus } from "@bindings/RunStatus";
import type { Task } from "@bindings/Task";
import type { TaskStatus } from "@bindings/TaskStatus";
import type { ToolDetail } from "@bindings/ToolDetail";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { ToolCall } from "../lib/toolcall";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import type { TurnDiffStat } from "@bindings/TurnDiffStat";
import { turnStat } from "../lib/diff";
import { REPO, ago, capabilitiesOf, driverOf, uid } from "./fixtures";

export const planned = (key: string, title: string, goal: string, assignee: string | null, deps: string[] = []): PlannedTask =>
  ({ key, title, spec: { goal, scope: { allow: [], deny: [] }, interfaces: [], acceptance: ["npm test"], references: [] }, depends_on: deps, assignee, reviewer: null, fresh: true, restore: false, reviewer_fresh: true });

export function run(init: { title: string; request: string; planner: Agent; worker: Agent; team: Agent[]; status: RunStatus; plan: PlannedTask[]; minutesAgo: number }): Run {
  return {
    origin_chat_id: null, work_id: null, id: uid(), title: init.title, request: init.request, planner: init.planner.id, status: init.status,
    config: {
      worker: init.worker.id, reviewer: null, auto_approve: false, max_attempts: 2, team: init.team.map((a) => a.id),
      policy: { continuation: null, plan_approval: "required", land: "manual", human_ask: "allow", ask_timeout_minutes: 30, spawn: false, max_agents: 6, spawn_models: null, approvals: "guard" },
    },
    repo: REPO, base_branch: "main", branch: "crossagents/oauth-login",
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" }, continuation: null, lead_note: null, note: null,
    plan: init.plan, landed: null, nothing_to_land: false, summary: null, checks: [], checks_state: null,
    delivery: { state: init.status === "completed" ? "pending" : "unknown", target: "main", reference: init.status === "completed" ? "crossagents/oauth-login" : null, version: null, verification: "unverified" },
    pending_since: init.status === "completed" || init.status === "awaiting_approval" ? ago(Math.max(0, init.minutesAgo - 30)) : null,
    created_at: ago(init.minutesAgo), updated_at: ago(Math.max(0, init.minutesAgo - 30)),
  };
}

export function task(r: Run, p: PlannedTask, init: { status: TaskStatus; assignee?: Agent; template?: Agent; minutesAgo: number; summary?: string; failure?: string; diffStat?: string; progress?: string; checks?: Task["report"]["checks"] }): Task {
  return {
    id: uid(), run_id: r.id, key: p.key, title: p.title, spec: p.spec, depends_on: p.depends_on, issuer: r.planner,
    assignee: init.assignee?.id ?? null, reviewer: null, worker_template: init.template?.id ?? null, reviewer_template: null,
    worker_fresh: true, worker_restore: false, reviewer_fresh: true, status: init.status, attempts: 1, runs: [], nudges: 0,
    branch: `crossagents/oauth-login/${p.key}`, worktree: `${REPO}/.crossagents/worktrees/${p.key}`,
    report: { summary: init.summary ?? null, checks: init.checks ?? [], diff_stat: init.diffStat ?? null, failure: init.failure ?? null, question: null, question_message: null, review: null, rework: [], verification: null, verified_sha: init.checks?.length ? "9f2c1ab" : null, receipt: init.checks?.length ? { sha: "9f2c1ab", spec: p.spec, commands: p.spec.acceptance, reviewer: p.reviewer, reviewer_fresh: p.reviewer_fresh } : null, interrupted: false, unchecked: !p.spec.acceptance.length, forced: null },
    parent: null, progress: init.progress ?? null, handoffs: [], created_at: ago(init.minutesAgo), updated_at: ago(Math.max(0, init.minutesAgo - 5)),
  };
}

type FixtureTool = Omit<ToolCall, "key">;
type FixtureItem = Exclude<TranscriptItem, { type: "tool_call" }> | FixtureTool;

export const tool = (title: string, kind: string, lifecycle: ToolLifecycle, detail?: Partial<ToolDetail>, output?: string): FixtureTool =>
  ({ type: "tool_call", tool_call_id: uid(), title, kind, lifecycle, ...(output !== undefined ? { output } : {}), ...(detail ? { detail: { changes: [], ...detail } } : {}) });
export const say = (text: string): TranscriptItem => ({ type: "output", stream: "text", text });
export const think = (text: string): TranscriptItem => ({ type: "output", stream: "thought", text });

type FixtureTurn = { receipt: MessageReceipt; turn: Omit<TranscriptTurn, "items"> & { items: FixtureItem[] }; queued: boolean; diff?: string };
export function turn(init: { input: string; from?: MessageSource; minutesAgo: number; took?: number; items: FixtureItem[]; diff?: string; source?: TurnDiffStat["source"]; running?: boolean; queued?: boolean }): FixtureTurn {
  const started = ago(init.minutesAgo);
  const stat = init.diff ? turnStat(init.diff, init.source ?? "driver") : undefined;
  const message_id = uid();
  return {
    receipt: { accepted_seq: 0, accepted_at: started, execution_seq: null, message_id, input: init.input, from: init.from ?? { kind: "human" }, ...(init.queued ? { queued_reason: "turn_running" } : {}) },
    turn: { seq: 0, message_id, started_at: started, completed_at: init.queued || init.running ? null : ago(Math.max(0, init.minutesAgo - (init.took ?? 2))), stop_reason: init.queued || init.running ? null : "end_turn", items: init.items, ...(stat ? { diff: stat } : {}) },
    queued: Boolean(init.queued), diff: init.diff,
  };
}

export function contextParts(used: number, size: number) {
  const fixed = { system_prompt: 2_848, system_tools: 14_200, mcp_tools: 3_100, skills: 2_505 };
  const messages = Math.max(0, used - Object.values(fixed).reduce((a, b) => a + b, 0));
  return [
    { id: "system_prompt", name: "System prompt", tokens: fixed.system_prompt, kind: "used" },
    { id: "system_tools", name: "System tools", tokens: fixed.system_tools, kind: "used" },
    { id: "mcp_tools", name: "MCP tools", tokens: fixed.mcp_tools, kind: "used" },
    { id: "skills", name: "Skills", tokens: fixed.skills, kind: "used" },
    { id: "messages", name: "Messages", tokens: messages, kind: "used" },
    { id: "free_space", name: "Free space", tokens: size - used, kind: "free" },
  ];
}

export function transcript(a: Agent, turns: FixtureTurn[], used = 38_000): Transcript {
  const entries: TimelineEntry[] = [];
  const messages: MessageReceipt[] = [];
  const pending: string[] = [];
  let seq = 0;
  let running = false;
  for (const fixture of turns) {
    const receipt = { ...fixture.receipt, accepted_seq: ++seq };
    entries.push({ kind: "receipt", seq, at: receipt.accepted_at, message_id: receipt.message_id });
    if (fixture.queued) pending.push(receipt.message_id);
    else {
      receipt.execution_seq = ++seq;
      const items: TranscriptItem[] = fixture.turn.items.map(item => item.type === "tool_call"
        ? { ...item, key: { agent_id: a.id, session_instance_id: `fixture-${a.id}`, message_id: receipt.message_id, vendor_call_id: item.tool_call_id } }
        : item);
      entries.push({ kind: "turn", ...fixture.turn, items, seq });
      running ||= !fixture.turn.completed_at;
    }
    messages.push(receipt);
  }
  return {
    agent: a, driver: driverOf(a.plugin), capabilities: capabilitiesOf(a.plugin),
    delivery: { state: a.plugin === "external" ? "held" : running ? "turn" : pending.length ? "starting" : "idle", queued: pending.length },
    entries, messages, pending, active_turn: null, early_steer_reads: [], team: [],
    usage: { used, size: 200_000, cost_usd: a.plugin === "claude" ? 0.42 : null, tokens: { input: used * 2, cached_input: used, cache_write_input: 0, requests: null, output: Math.round(used / 4), reasoning_output: Math.round(used / 10), total: used * 2 }, ...(a.plugin === "claude" ? { parts: contextParts(used, 200_000) } : {}) },
    last_seq: seq,
  };
}

export function fileDiff(path: string, line: number, remove: string[], add: string[], context: string[] = []): string {
  const isNew = remove.length === 0 && context.length === 0 && line === 0;
  const head = [`diff --git a/${path} b/${path}`, isNew ? "new file mode 100644" : "index 3f2a1c4..9b8e7d2 100644", isNew ? "--- /dev/null" : `--- a/${path}`, `+++ b/${path}`, `@@ -${isNew ? 0 : line},${remove.length + context.length} +${isNew ? 1 : line},${add.length + context.length} @@`];
  return [...head, ...context.map((c) => ` ${c}`), ...remove.map((r) => `-${r}`), ...add.map((a) => `+${a}`), ""].join("\n");
}
