// Compact typed builders for `preview:mock`.
import type { Agent } from "@bindings/Agent";
import type { AgentStatus } from "@bindings/AgentStatus";
import type { Capabilities } from "@bindings/Capabilities";
import type { Device } from "@bindings/Device";
import type { DriverKind } from "@bindings/DriverKind";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { QuotaResponse } from "@bindings/QuotaResponse";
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
  name: string; plugin: "claude" | "codex" | "codebuddy" | "cursor" | "mock"; model?: string;
  status?: AgentStatus; cwd?: string; home?: string;
  createdMinutesAgo?: number; topic?: string; recruitedBy?: string; now?: AgentNow | null;
};

export function agent(init: AgentInit): Agent & AgentRelations {
  return {
    ...(init.now !== undefined ? { now: init.now } : {}),
    id: uid(),
    name: init.name,
    name_source: "chosen",
    topic: init.topic ?? null,
    archived_at: null,
    plugin: init.plugin,
    driver: null,
    model: init.model ?? null,
    home: init.home ?? (init.cwd && !init.cwd.includes("/worktrees/") ? init.cwd : REPO),
    cwd: init.cwd ?? REPO,
    config: init.recruitedBy ? { spawned_by_agent: init.recruitedBy } : {},
    status: init.status ?? "idle",
    created_at: ago(init.createdMinutesAgo ?? 60 * 24 * 3),
    updated_at: ago(init.createdMinutesAgo ?? 60 * 24 * 3),
  };
}

export function team() {
  return {
    ada: agent({ name: "Ada", plugin: "claude", model: "claude-opus-4-1" }),
    rex: agent({ name: "Rex", plugin: "codex", model: "gpt-5-codex" }),
    mia: agent({ name: "Mia", plugin: "claude", model: "claude-sonnet-4-5" }),
    sam: agent({ name: "Sam", plugin: "claude", model: "claude-opus-4-1" }),
  };
}

export const clone = (of: Agent, suffix: string, status: AgentStatus, cwd: string): Agent =>
  agent({ name: `${of.name}-${suffix}`, plugin: of.plugin as AgentInit["plugin"], model: of.model ?? undefined, status, cwd, createdMinutesAgo: 40 });

export const devices = (): Device[] => [
  { id: "dev-mock", name: "工作站", level: "admin", created_at: ago(60 * 24 * 12), last_seen_at: ago(2), os: "windows" },
  { id: uid(), name: "我的 iPhone", level: "write", created_at: ago(60 * 24 * 5), last_seen_at: ago(60 * 3), os: "ios" },
  { id: uid(), name: "旧笔记本", level: "write", created_at: ago(60 * 24 * 30), last_seen_at: ago(60 * 24 * 9), revoked_at: ago(60 * 24 * 8) },
];

const plugins = (): PluginInfo[] => [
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

const quota = (): QuotaResponse => ({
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
