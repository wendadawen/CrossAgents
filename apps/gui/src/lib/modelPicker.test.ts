import assert from "node:assert/strict";
import { test } from "node:test";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { ModelSelection } from "@bindings/ModelSelection";
import type { PluginInfo } from "@bindings/PluginInfo";
import {
  applyModelPolicy,
  catalogModels,
  emptyReasonMessage,
  isAccountUsable,
  isPluginRunnable,
  projectSelectableModels,
} from "./modelPicker.ts";

function makePlugin(
  name: string,
  allModels: string[],
  opts?: {
    selection?: ModelSelection;
    installed?: boolean;
    belowMinimum?: boolean;
    modelsPinned?: boolean;
    models?: string[];
  },
): PluginInfo {
  const selection = opts?.selection ?? { mode: "all" };
  const models =
    opts?.models ??
    (selection.mode === "all"
      ? allModels
      : selection.mode === "none"
        ? []
        : allModels.filter((m) => selection.models.includes(m)));
  return {
    name,
    models,
    all_models: allModels,
    selection,
    models_pinned: opts?.modelsPinned ?? false,
    driver: "claude-native",
    capabilities: { resume: true, interrupt: true, set_model: true } as PluginInfo["capabilities"],
    multi_account: true,
    efforts: [],
    efforts_by_model: {},
    speeds_by_model: {},
    cli: {
      installed: opts?.installed ?? true,
      probing: false,
      below_minimum: opts?.belowMinimum ?? false,
      unverified: false,
      can_upgrade: false,
      self_checking: false,
    },
  };
}

function makeAccount(
  provider: string,
  id: string,
  opts?: {
    loggedIn?: boolean;
    atRisk?: string;
    egressBlock?: string;
    models?: string[];
  },
): AccountQuota {
  return {
    account: { id, provider, label: id } as AccountQuota["account"],
    status: { logged_in: opts?.loggedIn ?? true, rate_limits: [], limits: [] } as unknown as AccountQuota["status"],
    models: (opts?.models ?? []).map((m) => ({ id: m, name: m }) as AccountQuota["models"][number]),
    agents: [],
    at_risk: opts?.atRisk,
    egress_block: opts?.egressBlock,
  };
}

test("Layer 1 & 3: catalogModels + applyModelPolicy keep relay multi-vendor models and honor All/None/Selected", () => {
  const relayPlugin = makePlugin("claude", ["claude-opus-4-5", "claude-sonnet-4-5"]);
  const relayAcc = makeAccount("claude", "vm2api", {
    models: ["claude-opus-4-5", "gpt-5.2", "gpt-4o"],
  });

  assert.deepEqual(catalogModels(relayPlugin, [relayAcc], "vm2api"), [
    "claude-opus-4-5",
    "gpt-5.2",
    "gpt-4o",
  ]);
  assert.deepEqual(catalogModels(relayPlugin, [relayAcc]), [
    "claude-opus-4-5",
    "claude-sonnet-4-5",
    "gpt-5.2",
    "gpt-4o",
  ]);

  assert.deepEqual(applyModelPolicy(["a", "b", "c"], { mode: "none" }), []);
  assert.deepEqual(applyModelPolicy(["a", "b", "c"], { mode: "all" }), ["a", "b", "c"]);
  assert.deepEqual(applyModelPolicy(["a", "b", "c"], { mode: "selected", models: ["c", "a"] }), ["a", "c"]);
});

test("Layer 2: Readiness rejects unlogged-in, at_risk, egress_block, missing/old CLI", () => {
  const claude = makePlugin("claude", ["claude-opus"]);
  const unlogged = makeAccount("claude", "off", { loggedIn: false });
  const risky = makeAccount("claude", "risk", { loggedIn: true, atRisk: "paused" });
  const blocked = makeAccount("claude", "blk", { loggedIn: true, egressBlock: "confirm" });
  const ok = makeAccount("claude", "ok", { loggedIn: true });

  assert.equal(isAccountUsable(unlogged), false);
  assert.equal(isAccountUsable(risky), false);
  assert.equal(isAccountUsable(blocked), false);
  assert.equal(isAccountUsable(ok), true);

  assert.equal(isPluginRunnable(claude, [unlogged, risky, blocked], false, true), false);
  assert.equal(isPluginRunnable(claude, [unlogged, ok], false, true), true);

  const missingCli = makePlugin("codex", ["gpt-5"], { installed: false });
  assert.equal(isPluginRunnable(missingCli, [makeAccount("codex", "c1")], false, true), false);

  const oldCli = makePlugin("codex", ["gpt-5"], { installed: true, belowMinimum: true });
  assert.equal(isPluginRunnable(oldCli, [makeAccount("codex", "c1")], false, true), false);
});

test("Layer 4: Projection never selects unlogged-in vendors or unhealthy accounts", () => {
  const claude = makePlugin("claude", ["claude-opus", "claude-sonnet"]);
  const codex = makePlugin("codex", ["gpt-5"]);
  const accounts = [
    makeAccount("claude", "c-off", { loggedIn: false, models: ["claude-opus"] }),
    makeAccount("claude", "c-risk", { loggedIn: true, atRisk: "429", models: ["claude-opus"] }),
    makeAccount("claude", "c-ok", { loggedIn: true, models: ["claude-sonnet", "gpt-5.2"] }),
    makeAccount("codex", "x-off", { loggedIn: false, models: ["gpt-5"] }),
  ];

  const proj = projectSelectableModels([claude, codex], accounts, { quotaLoaded: true });

  // Codex has only an unlogged-in account, so it is completely excluded.
  assert.deepEqual(
    proj.usablePlugins.map((p) => p.name),
    ["claude"],
  );
  assert.deepEqual(proj.usablePlugins[0].models, ["claude-sonnet", "gpt-5.2"]);
  assert.deepEqual(
    proj.usableAccountsOf("claude").map((a) => a.account.id),
    ["c-ok"],
  );
  assert.deepEqual(proj.usableAccountsOf("codex"), []);
  assert.deepEqual(proj.modelsFor("codex"), []);
  assert.deepEqual(proj.modelsFor("claude", "c-off"), []);
  assert.deepEqual(proj.modelsFor("claude", "c-risk"), []);
  assert.deepEqual(proj.modelsFor("claude", "c-ok"), ["claude-sonnet", "gpt-5.2"]);

  // Remembered choices pointing to unlogged-in vendor or unhealthy account are invalid.
  assert.equal(proj.isValidChoice({ plugin: "codex", model: "gpt-5" }), false);
  assert.equal(proj.isValidChoice({ plugin: "claude", model: "claude-opus", account: "c-off" }), false);
  assert.equal(proj.isValidChoice({ plugin: "claude", model: "claude-opus", account: "c-risk" }), false);
  assert.equal(proj.isValidChoice({ plugin: "claude", model: "gpt-5.2", account: "c-ok" }), true);
  assert.deepEqual(proj.defaultChoice(), { plugin: "claude", model: "claude-sonnet" });
  assert.equal(proj.emptyReason, null);
});

test("Layer 4: emptyReason cleanly distinguishes all_models_closed vs no_login vs no_cli", () => {
  const closedClaude = makePlugin("claude", ["claude-opus"], { selection: { mode: "none" } });
  const okAccount = makeAccount("claude", "c1", { loggedIn: true });

  const closedProj = projectSelectableModels([closedClaude], [okAccount], { quotaLoaded: true });
  assert.deepEqual(closedProj.usablePlugins, []);
  assert.equal(closedProj.emptyReason, "all_models_closed");
  assert.equal(emptyReasonMessage(closedProj.emptyReason), "已关闭全部模型，请在设置 → AI 服务中开启");

  const openClaude = makePlugin("claude", ["claude-opus"], { selection: { mode: "all" } });
  const unloggedProj = projectSelectableModels(
    [openClaude],
    [makeAccount("claude", "c1", { loggedIn: false })],
    { quotaLoaded: true },
  );
  assert.deepEqual(unloggedProj.usablePlugins, []);
  assert.equal(unloggedProj.emptyReason, "no_login");
  assert.equal(emptyReasonMessage(unloggedProj.emptyReason), "请先登录账号");

  const noCliProj = projectSelectableModels(
    [makePlugin("claude", ["claude-opus"], { installed: false })],
    [],
    { quotaLoaded: true },
  );
  assert.deepEqual(noCliProj.usablePlugins, []);
  assert.equal(noCliProj.emptyReason, "no_cli");
});

test("Layer 4: remote nodes rely on node-reported models rather than local hub accounts", () => {
  const remoteClaude = makePlugin("claude", ["claude-opus"], { installed: true });
  const remoteEmpty = makePlugin("codex", [], { installed: true, models: [] });

  const proj = projectSelectableModels([remoteClaude, remoteEmpty], [], {
    quotaLoaded: true,
    isRemoteNode: true,
  });

  assert.deepEqual(
    proj.usablePlugins.map((p) => p.name),
    ["claude"],
  );
  assert.equal(proj.isValidChoice({ plugin: "claude", model: "claude-opus" }), true);
  assert.equal(proj.isValidChoice({ plugin: "claude", model: "claude-opus", account: "local-acc" }), false);
  assert.equal(proj.emptyReason, null);
});
