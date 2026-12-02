// Compact typed builders for `preview:mock`.
import type { Agent } from "@bindings/Agent";
import type { AgentProfile } from "@bindings/AgentProfile";
import type { AgentStatus } from "@bindings/AgentStatus";
import type { Capabilities } from "@bindings/Capabilities";
import type { Device } from "@bindings/Device";
import type { DriverKind } from "@bindings/DriverKind";
import type { MessageSource } from "@bindings/MessageSource";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { QuotaResponse } from "@bindings/QuotaResponse";
import type { Role } from "@bindings/Role";
import type { Run } from "@bindings/Run";
import type { RunStatus } from "@bindings/RunStatus";
import type { Task } from "@bindings/Task";
import type { TaskStatus } from "@bindings/TaskStatus";
import type { ToolDetail } from "@bindings/ToolDetail";
import type { ToolStatus } from "@bindings/ToolStatus";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import type { TurnDiffStat } from "@bindings/TurnDiffStat";
import { turnStat } from "../lib/diff";
import type { AgentNow, AgentRelations } from "../lib/relations";
import { emptyState, type MockState } from "./mockState";

export const REPO = "C:/work/shop";
export const NOTES_REPO = "C:/work/notes";
export const HUB_MACHINE = { os: "macos", hostname: "dev-workstation" } as const;
export const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

let counter = 0;
export function uid(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) return crypto.randomUUID();
  counter += 1;
  const hex = (Date.now().toString(16).padStart(12, "0") + counter.toString(16).padStart(20, "0")).slice(-32);
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

const CAPS: Record<DriverKind, Capabilities> = {
  "codex-native": { streaming: true, interrupt: true, steer: true, mcp: true, multi_session: true, resume: true, move_cwd: true, fork: true, rollback: true, revert_files: false, set_model: true, structured_diff: true, usage: true, rate_limits: true, permission_callback: true, compaction: true, attachments: { image: true, pdf: false, text: true } },
  "claude-native": { streaming: true, interrupt: true, steer: true, mcp: true, multi_session: false, resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false, set_model: true, structured_diff: false, usage: true, rate_limits: true, permission_callback: true, compaction: true, attachments: { image: true, pdf: true, text: true } },
  "codebuddy-native": { streaming: true, interrupt: true, steer: false, mcp: true, multi_session: false, resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false, set_model: true, structured_diff: false, usage: true, rate_limits: true, permission_callback: true, compaction: true, attachments: { image: true, pdf: true, text: true } },
  "cursor-native": { streaming: true, interrupt: true, steer: false, mcp: true, multi_session: false, resume: true, move_cwd: false, fork: false, rollback: false, revert_files: false, set_model: true, structured_diff: false, usage: false, rate_limits: false, permission_callback: false, compaction: false, attachments: null },
  "antigravity-native": { streaming: true, interrupt: true, steer: false, mcp: false, multi_session: false, resume: true, move_cwd: false, fork: false, rollback: false, revert_files: false, set_model: true, structured_diff: false, usage: true, rate_limits: false, permission_callback: false, compaction: false, attachments: { image: true, pdf: false, text: true } },
  "qoder-native": { streaming: true, interrupt: true, steer: false, mcp: true, multi_session: false, resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false, set_model: true, structured_diff: false, usage: true, rate_limits: true, permission_callback: true, compaction: true, attachments: { image: true, pdf: true, text: true } },
  "acp-generic": { streaming: true, interrupt: true, steer: false, mcp: true, multi_session: false, resume: false, move_cwd: false, fork: false, rollback: false, revert_files: false, set_model: false, structured_diff: false, usage: true, rate_limits: false, permission_callback: true, compaction: false, attachments: null },
};

export const driverOf = (plugin: string): DriverKind =>
  plugin === "codex" ? "codex-native" : plugin === "claude" ? "claude-native" : plugin === "codebuddy" ? "codebuddy-native" : plugin === "cursor" ? "cursor-native" : plugin === "antigravity" ? "antigravity-native" : plugin === "qoder" ? "qoder-native" : "acp-generic";
export const capabilitiesOf = (plugin: string): Capabilities => CAPS[driverOf(plugin)];

type AgentInit = {
  name: string; plugin: "claude" | "codex" | "codebuddy" | "cursor" | "mock"; model?: string; role: Role;
  status?: AgentStatus; cwd?: string; home?: string; profile?: Partial<AgentProfile> & { display_name?: string };
  createdMinutesAgo?: number; topic?: string; recruitedBy?: string; now?: AgentNow | null;
};

export function agent(init: AgentInit): Agent & AgentRelations {
  const { display_name, ...restProfile } = init.profile ?? {};
  return {
    ...(init.now !== undefined ? { now: init.now } : {}),
    id: uid(),
    name: display_name ?? init.name,
    name_source: "chosen",
    topic: init.topic ?? null,
    archived_at: null,
    plugin: init.plugin,
    driver: null,
    model: init.model ?? null,
    node: null,
    role: init.role,
    home: init.home ?? (init.cwd && !init.cwd.includes("/worktrees/") ? init.cwd : REPO),
    cwd: init.cwd ?? REPO,
    config: init.recruitedBy ? { spawned_by_agent: init.recruitedBy } : {},
    status: init.status ?? "idle",
    created_at: ago(init.createdMinutesAgo ?? 60 * 24 * 3),
    updated_at: ago(init.createdMinutesAgo ?? 60 * 24 * 3),
    profile: { avatar: null, color: null, ...restProfile } as AgentProfile,
  };
}

export function team() {
  return {
    ada: agent({ name: "ada", plugin: "claude", model: "claude-opus-4-1", role: "planner", profile: { display_name: "Ada", color: "indigo" } }),
    rex: agent({ name: "rex", plugin: "codex", model: "gpt-5-codex", role: "worker", profile: { display_name: "Rex", color: "sky" } }),
    mia: agent({ name: "mia", plugin: "claude", model: "claude-sonnet-4-5", role: "worker", profile: { display_name: "Mia", color: "rose" } }),
    sam: agent({ name: "sam", plugin: "claude", model: "claude-opus-4-1", role: "reviewer", profile: { display_name: "Sam", color: "amber" } }),
  };
}

export const clone = (of: Agent, suffix: string, status: AgentStatus, cwd: string): Agent =>
  ({ ...agent({ name: `${of.name}-${suffix}`, plugin: of.plugin as AgentInit["plugin"], model: of.model ?? undefined, role: of.role, status, cwd, createdMinutesAgo: 40 }), profile: { ...of.profile } });

export const devices = (): Device[] => [
  { id: "dev-mock", name: "工作站", kind: "client", level: "admin", created_at: ago(60 * 24 * 12), last_seen_at: ago(2), os: "windows" },
  { id: uid(), name: "build-node", kind: "node", level: "read", created_at: ago(60 * 24 * 5), last_seen_at: ago(60 * 3), os: "linux" },
  { id: uid(), name: "旧笔记本", kind: "client", level: "write", created_at: ago(60 * 24 * 30), last_seen_at: ago(60 * 24 * 9), revoked_at: ago(60 * 24 * 8) },
];

export const planned = (key: string, title: string, goal: string, assignee: string | null, deps: string[] = []): PlannedTask =>
  ({ key, title, spec: { goal, scope: { allow: [], deny: [] }, interfaces: [], acceptance: ["npm test"], references: [] }, depends_on: deps, assignee, reviewer: null, fresh: true, restore: false, reviewer_fresh: true });

export function run(init: { title: string; request: string; planner: Agent; worker: Agent; team: Agent[]; status: RunStatus; plan: PlannedTask[]; minutesAgo: number }): Run {
  return {
    origin_chat_id: null, work_id: null, id: uid(), title: init.title, request: init.request, planner: init.planner.id, status: init.status,
    config: {
      worker: init.worker.id, reviewer: null, auto_approve: false, max_attempts: 2, team: init.team.map((a) => a.id),
      policy: { continuation: null, plan_approval: "required", land: "manual", human_ask: "allow", ask_timeout_minutes: 30, spawn: false, max_agents: 6, spawn_models: null, approvals: "guard" },
    },
    repo: REPO, base_branch: "main", branch: "crossagents/oauth-login", in_place: false,
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" }, continuation: null, lead_note: null, note: null,
    plan: init.plan, landed: null, nothing_to_land: false, summary: null, checks: [], checks_state: null,
    created_at: ago(init.minutesAgo), updated_at: ago(Math.max(0, init.minutesAgo - 30)),
  };
}

export function task(r: Run, p: PlannedTask, init: { status: TaskStatus; assignee?: Agent; template?: Agent; minutesAgo: number; summary?: string; failure?: string; diffStat?: string; progress?: string; checks?: Task["report"]["checks"] }): Task {
  return {
    id: uid(), run_id: r.id, key: p.key, title: p.title, spec: p.spec, depends_on: p.depends_on, issuer: r.planner,
    assignee: init.assignee?.id ?? null, reviewer: null, worker_template: init.template?.id ?? null, reviewer_template: null,
    worker_fresh: true, worker_restore: false, reviewer_fresh: true, status: init.status, attempts: 1, runs: [], nudges: 0,
    branch: `crossagents/oauth-login/${p.key}`, worktree: `${REPO}/.crossagents/worktrees/${p.key}`,
    report: { summary: init.summary ?? null, checks: init.checks ?? [], diff_stat: init.diffStat ?? null, failure: init.failure ?? null, question: null, question_message: null, review: null, rework: [], verification: null, verified_sha: init.checks?.length ? "9f2c1ab" : null, interrupted: false, unchecked: !init.checks?.length, forced: null },
    parent: null, progress: init.progress ?? null, handoffs: [], created_at: ago(init.minutesAgo), updated_at: ago(Math.max(0, init.minutesAgo - 5)),
  };
}

export const tool = (title: string, kind: string, status: ToolStatus = "completed", detail?: Partial<ToolDetail>, output?: string): TranscriptItem =>
  ({ type: "tool_call", tool_call_id: uid(), title, kind, status, ...(output !== undefined ? { output } : {}), ...(detail ? { detail: { changes: [], ...detail } } : {}) });
export const say = (text: string): TranscriptItem => ({ type: "output", stream: "text", text });
export const think = (text: string): TranscriptItem => ({ type: "output", stream: "thought", text });

export function turn(init: { input: string; from?: MessageSource; minutesAgo: number; took?: number; items: TranscriptItem[]; diff?: string; source?: TurnDiffStat["source"]; running?: boolean; queued?: boolean }): { turn: TranscriptTurn; diff?: string } {
  const started = ago(init.minutesAgo);
  const stat = init.diff ? turnStat(init.diff, init.source ?? "driver") : undefined;
  return {
    turn: { seq: 0, message_id: uid(), input: init.input, from: init.from ?? { kind: "human" }, sent_at: started, started_at: init.queued ? null : started, completed_at: init.queued || init.running ? null : ago(Math.max(0, init.minutesAgo - (init.took ?? 2))), stop_reason: init.queued || init.running ? null : "end_turn", items: init.items, ...(stat ? { diff: stat } : {}) },
    diff: init.diff,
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

export function transcript(a: Agent, turns: { turn: TranscriptTurn }[], used = 38_000): Transcript {
  const list = turns.map((t, i) => ({ ...t.turn, seq: t.turn.seq || i + 1 }));
  const waiting = list.filter((t) => !t.started_at && !t.completed_at).length;
  const running = list.some((t) => !!t.started_at && !t.completed_at);
  return {
    agent: a, driver: driverOf(a.plugin), capabilities: capabilitiesOf(a.plugin),
    delivery: { state: a.plugin === "external" ? "held" : running ? "turn" : waiting ? "starting" : "idle", queued: waiting },
    entries: list.map((turn) => ({ kind: "turn" as const, ...turn })), team: [],
    usage: { used, size: 200_000, cost_usd: a.plugin === "claude" ? 0.42 : null, tokens: { input: used * 2, cached_input: used, cache_write_input: 0, requests: null, output: Math.round(used / 4), reasoning_output: Math.round(used / 10), total: used * 2 }, ...(a.plugin === "claude" ? { parts: contextParts(used, 200_000) } : {}) },
    last_seq: list.length,
  };
}

export function fileDiff(path: string, line: number, remove: string[], add: string[], context: string[] = []): string {
  const isNew = remove.length === 0 && context.length === 0 && line === 0;
  const head = [`diff --git a/${path} b/${path}`, isNew ? "new file mode 100644" : "index 3f2a1c4..9b8e7d2 100644", isNew ? "--- /dev/null" : `--- a/${path}`, `+++ b/${path}`, `@@ -${isNew ? 0 : line},${remove.length + context.length} +${isNew ? 1 : line},${add.length + context.length} @@`];
  return [...head, ...context.map((c) => ` ${c}`), ...remove.map((r) => `-${r}`), ...add.map((a) => `+${a}`), ""].join("\n");
}

export const plugins = (): PluginInfo[] => [
  {
    name: "claude", models: ["claude-opus-4-1", "claude-sonnet-4-5", "claude-haiku-4-5"], all_models: ["claude-opus-4-1", "claude-sonnet-4-5", "claude-haiku-4-5"],
    selection: { mode: "all" }, models_pinned: false, multi_account: true, driver: "claude-native", capabilities: capabilitiesOf("claude"),
    efforts: ["low", "medium", "high", "xhigh", "max"], efforts_by_model: {}, speeds_by_model: {},
    cli: { installed: true, probing: false, path: "/usr/local/bin/claude", source: "bundled", version: "2.1.304", min_version: "2.0.0", below_minimum: false, verified: ["2.1"], unverified: false, version_status: "verified", last_ok_at: ago(60), self_checking: false, install_hint: "npm i -g @anthropic-ai/claude-code", docs: "https://docs.claude.com/en/docs/claude-code/setup", can_upgrade: false, described_by: "built-in" },
  },
  {
    name: "codex", models: ["gpt-5-codex", "gpt-5.3-codex"], all_models: ["gpt-5-codex", "gpt-5.3-codex"],
    selection: { mode: "all" }, models_pinned: false, multi_account: true, driver: "codex-native", capabilities: capabilitiesOf("codex"),
    efforts: ["low", "medium", "high"], efforts_by_model: { "gpt-5.3-codex": ["low", "medium", "high", "xhigh"] }, speeds_by_model: { "gpt-5.3-codex": [{ id: "priority", name: "Fast" }] },
    cli: { installed: true, probing: false, path: "/usr/local/bin/codex", source: "path", version: "0.172.0", min_version: "0.100.0", below_minimum: false, verified: ["0.172"], unverified: false, version_status: "verified", self_checking: false, install_hint: "npm i -g @openai/codex", docs: "https://github.com/openai/codex", installed_via: "npm", upgrade_command: ["npm", "install", "-g", "@openai/codex@latest"], can_upgrade: true, described_by: "built-in" },
  },
  {
    name: "codebuddy", models: [], all_models: [], selection: { mode: "all" }, models_pinned: false, multi_account: false, driver: "codebuddy-native",
    capabilities: capabilitiesOf("codebuddy"), efforts: ["minimal", "low", "medium", "high"], efforts_by_model: {}, speeds_by_model: {},
    cli: { installed: false, probing: false, below_minimum: false, verified: ["2.173"], unverified: false, self_checking: false, install_hint: "npm i -g @tencent-ai/codebuddy-code", docs: "https://www.codebuddy.ai/", install_command: ["npm", "install", "-g", "@tencent-ai/codebuddy-code"], can_upgrade: false, described_by: "built-in" },
  },
];

export const quota = (): QuotaResponse => ({
  providers: ["claude", "codex", "codebuddy", "cursor", "antigravity"],
  accounts: [
    {
      account: { id: "claude-max", provider: "claude", label: "Claude 主力", home: "/Users/dev/.crossagents/accounts/claude-max", created_at: ago(60 * 24 * 12) },
      status: { logged_in: true, auth_mode: "claude_ai", email: "d***@example.com", plan: "max", subscription_until: null, rate_limits: [{ name: "5 小时", window_seconds: 18000, used_percent: 42, resets_at: ago(-120) }, { name: "每周", window_seconds: 604800, used_percent: 28, resets_at: ago(-3000) }], limit_reached: false, credits: null, limits: [], reset_credits: [], source: "snapshot", as_of: ago(5), note: null, login_unknown: false },
      models: [{ id: "claude-opus-4-1", name: "Opus 4.1", description: null, context_window: 200_000, speeds: [] }, { id: "claude-sonnet-4-5", name: "Sonnet 4.5", description: null, context_window: 200_000, speeds: [] }],
      agents: ["Ada", "Mia"],
    },
    {
      account: { id: "codex-pro", provider: "codex", label: "Codex Pro", home: "/Users/dev/.crossagents/accounts/codex-pro", created_at: ago(60 * 24 * 8) },
      status: { logged_in: true, auth_mode: "chatgpt", email: "c***@example.com", plan: "pro", subscription_until: null, rate_limits: [{ name: "5 小时", window_seconds: 18000, used_percent: 82, resets_at: ago(-45) }], limit_reached: false, credits: null, limits: [], reset_credits: [], source: "snapshot", as_of: ago(2), note: null, login_unknown: false },
      models: [{ id: "gpt-5-codex", name: "GPT-5 Codex", description: null, context_window: 200_000, speeds: [] }],
      agents: ["Rex"],
    },
  ],
});

export function emptyHub(): MockState {
  return { ...emptyState(), plugins: plugins(), quota: quota() };
}
