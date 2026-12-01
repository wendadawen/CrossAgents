import assert from "node:assert/strict";
import { test } from "node:test";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { CliInfo } from "@bindings/CliInfo";
import type { PluginInfo } from "@bindings/PluginInfo";
import { buildServiceRowInfo } from "./serviceRows.ts";

function makeCli(overrides: Partial<CliInfo> = {}): CliInfo {
  return {
    installed: true,
    below_minimum: false,
    probing: false,
    self_checking: false,
    can_upgrade: false,
    unverified: false,
    version: "1.0.0",
    source: "path",
    ...overrides,
  };
}

function makePlugin(overrides: Partial<PluginInfo> = {}): PluginInfo {
  return {
    name: "claude",
    cli: makeCli(),
    all_models: ["claude-sonnet-4", "claude-opus-4"],
    models: ["claude-sonnet-4"],
    selection: { mode: "selected", models: ["claude-sonnet-4"] },
    models_pinned: false,
    multi_account: true,
    driver: "claude-native",
    capabilities: {
      streaming: true,
      interrupt: true,
      steer: false,
      mcp: true,
      multi_session: false,
      resume: true,
      move_cwd: true,
      fork: false,
      rollback: false,
      revert_files: false,
      set_model: true,
      structured_diff: false,
      usage: true,
      rate_limits: true,
      permission_callback: true,
      compaction: true,
      attachments: null,
    },
    efforts: [],
    efforts_by_model: {},
    speeds_by_model: {},
    ...overrides,
  };
}

function makeAccount(overrides: Partial<AccountQuota> = {}): AccountQuota {
  return {
    account: {
      id: "acc-1",
      label: "主账号",
      provider: "claude",
      home: "/tmp/acc-1",
      created_at: "2026-01-01T00:00:00Z",
    },
    status: {
      logged_in: true,
      auth_mode: null,
      email: "alice@example.com",
      plan: "pro",
      subscription_until: null,
      rate_limits: [],
      limit_reached: false,
      credits: null,
      limits: [],
      reset_credits: [],
      source: null,
      as_of: null,
      note: null,
      login_unknown: false,
    },
    models: [{ id: "claude-sonnet-4", name: "Sonnet 4", description: null, context_window: null, speeds: [] }],
    agents: [],
    ...overrides,
  };
}

test("uninstalled CLI row shows idle dot, 未安装 status, 安装 pill opening CLI tab", () => {
  const info = buildServiceRowInfo(
    makePlugin({
      cli: makeCli({ installed: false, version: undefined, source: undefined }),
      all_models: [],
      selection: { mode: "none" },
    }),
    [],
  );
  assert.equal(info.dotStatus, "idle");
  assert.equal(info.statusWord, "未安装");
  assert.deepEqual(info.quickAction, { label: "安装", tab: "cli" });
  assert.equal(info.defaultTab, "cli");
  assert.equal(info.summaryText, "CLI 尚未安装");
});

test("installed CLI without healthy account shows wait dot, 待登录 status, 登录 pill opening Accounts tab", () => {
  const base = makeAccount();
  const info = buildServiceRowInfo(makePlugin(), [
    makeAccount({ status: { ...base.status, logged_in: false, email: null } }),
  ]);
  assert.equal(info.dotStatus, "wait");
  assert.equal(info.statusWord, "待登录");
  assert.deepEqual(info.quickAction, { label: "登录", tab: "accounts" });
  assert.equal(info.defaultTab, "accounts");
  assert.equal(info.summaryText, "主账号 · 已启用 1 个模型");
});

test("ready provider shows ok dot, 可用 status, model summary, and no quick-action pill", () => {
  const first = makeAccount();
  const info = buildServiceRowInfo(makePlugin({ selection: { mode: "all" } }), [
    first,
    makeAccount({ account: { ...first.account, id: "acc-2", label: "备用" } }),
  ]);
  assert.equal(info.dotStatus, "ok");
  assert.equal(info.statusWord, "可用");
  assert.equal(info.quickAction, undefined);
  assert.equal(info.defaultTab, "models");
  assert.equal(info.summaryText, "alice@example.com +1 · 已启用 2 个模型");
});

test("remote node row shows read-only CLI version & filtered model count without login prompts", () => {
  const info = buildServiceRowInfo(
    makePlugin({
      all_models: ["claude-sonnet-4", "gpt-5-codex"],
      models: ["claude-sonnet-4"],
      selection: { mode: "all" },
    }),
    [],
    { remote: true },
  );
  assert.equal(info.dotStatus, "ok");
  assert.equal(info.statusWord, "已安装");
  assert.equal(info.quickAction, undefined);
  assert.equal(info.defaultTab, "models");
  assert.equal(info.summaryText, "CLI 1.0.0 · 已启用 1 个模型");
});
