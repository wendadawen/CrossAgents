// Four-layer decoupled model picker projection:
//   1. Catalog: raw models reported per account + plugin `all_models`
//   2. Readiness: account usability + CLI installation/version + login availability
//   3. Policy: plugin `ModelSelection` (`All | None | Selected`)
//   4. Projection: usable plugins, usable accounts, valid choices, and empty-state reason

import type { AccountQuota, ModelSelection, PluginInfo } from "../../protocol/src/index.ts";

export type Choice = { plugin: string; model: string; account?: string };

export type EmptyModelReason = "no_login" | "all_models_closed" | "no_cli" | null;

export type ModelPickerOptions = {
  quotaLoaded: boolean;
  isRemoteNode?: boolean;
};

export type ModelPickerProjection = {
  usablePlugins: PluginInfo[];
  usableAccountsOf: (plugin: string) => AccountQuota[];
  modelsFor: (plugin: string, accountId?: string) => string[];
  isValidChoice: (choice: Choice | undefined) => boolean;
  defaultChoice: () => Choice | undefined;
  emptyReason: EmptyModelReason;
};

/** Whether an account is logged in and neither paused for risk nor blocked on egress. */
export function isAccountUsable(a: AccountQuota): boolean {
  return Boolean(a.status.logged_in && !a.at_risk && !a.egress_block);
}

function preferredAccount(accounts: readonly AccountQuota[]): AccountQuota | undefined {
  return accounts.find(isAccountUsable);
}

function resolvedEnabledSet(all: readonly string[], selection: ModelSelection): Set<string> {
  if (selection.mode === "all") return new Set(all);
  if (selection.mode === "none") return new Set();
  const allowed = new Set(all);
  return new Set(selection.models.filter((m) => allowed.has(m)));
}

// ---- Layer 1: Catalog ------------------------------------------------------------------

/** Raw model IDs known for `(plugin, accountId?)` before readiness or selection policy. */
export function catalogModels(
  plugin: PluginInfo,
  accounts: readonly AccountQuota[],
  accountId?: string,
): string[] {
  if (plugin.models_pinned) return [...plugin.all_models];
  if (accountId) {
    const acc = accounts.find((a) => a.account.provider === plugin.name && a.account.id === accountId);
    if (acc && acc.models.length > 0) return acc.models.map((m) => m.id);
    return [...plugin.all_models];
  }
  const seen = new Set<string>();
  const out: string[] = [];
  for (const m of plugin.all_models) {
    if (!seen.has(m)) {
      seen.add(m);
      out.push(m);
    }
  }
  for (const acc of accounts) {
    if (acc.account.provider !== plugin.name) continue;
    for (const m of acc.models) {
      if (!seen.has(m.id)) {
        seen.add(m.id);
        out.push(m.id);
      }
    }
  }
  return out;
}

// ---- Layer 2: Readiness ----------------------------------------------------------------

function hasUsableCli(plugin: PluginInfo): boolean {
  return !plugin.cli || (plugin.cli.installed && !plugin.cli.below_minimum);
}

/**
 * Whether `plugin` is runnable on this execution target:
 * - Remote node: CLI is installed & valid and the node reports offered models (`p.models.length > 0`).
 * - Local/centre: CLI is installed & valid, and when `quotaLoaded` is true, at least one usable
 *   logged-in account exists for the vendor.
 */
export function isPluginRunnable(
  plugin: PluginInfo,
  accounts: readonly AccountQuota[],
  isRemoteNode = false,
  quotaLoaded = true,
): boolean {
  if (plugin.name === "external") return false;
  if (!hasUsableCli(plugin)) return false;
  if (isRemoteNode) {
    return plugin.models.length > 0 || (plugin.selection.mode === "none" && plugin.all_models.length > 0);
  }
  if (quotaLoaded) {
    return accounts.some((a) => a.account.provider === plugin.name && isAccountUsable(a));
  }
  return plugin.all_models.length > 0 || plugin.models.length > 0;
}

// ---- Layer 3: Policy -------------------------------------------------------------------

/** Filter `catalog` according to `selection` (`All | None | Selected`), preserving catalog order. */
export function applyModelPolicy(catalog: readonly string[], selection: ModelSelection): string[] {
  if (selection.mode === "none") return [];
  if (selection.mode === "all") return [...catalog];
  const allowed = resolvedEnabledSet(catalog, selection);
  return catalog.filter((m) => allowed.has(m));
}

// ---- Layer 4: Projection ---------------------------------------------------------------

function uniqueModelsAcrossAccounts(
  plugin: PluginInfo,
  usableAccounts: readonly AccountQuota[],
): string[] {
  if (plugin.models_pinned) return [...plugin.all_models];
  const perAccount = usableAccounts.map((acc) => catalogModels(plugin, usableAccounts, acc.account.id));
  const seen = new Set<string>();
  const out: string[] = [];
  // Prefer plugin.all_models order for models present in usable accounts, then any extra account models.
  const unionSet = new Set(perAccount.flat());
  for (const m of plugin.all_models) {
    if (unionSet.has(m) && !seen.has(m)) {
      seen.add(m);
      out.push(m);
    }
  }
  for (const list of perAccount) {
    for (const m of list) {
      if (!seen.has(m)) {
        seen.add(m);
        out.push(m);
      }
    }
  }
  return out;
}

export function projectSelectableModels(
  plugins: readonly PluginInfo[],
  accounts: readonly AccountQuota[],
  options: ModelPickerOptions,
): ModelPickerProjection {
  const isRemoteNode = Boolean(options.isRemoteNode);
  const quotaLoaded = options.quotaLoaded;
  const pluginByName = new Map(plugins.map((p) => [p.name, p]));

  const usableAccountsOf = (plugin: string): AccountQuota[] => {
    if (isRemoteNode) return [];
    return accounts.filter((a) => a.account.provider === plugin && isAccountUsable(a));
  };

  const modelsFor = (pluginName: string, accountId?: string): string[] => {
    const p = pluginByName.get(pluginName);
    if (!p || !isPluginRunnable(p, accounts, isRemoteNode, quotaLoaded)) return [];
    if (p.selection.mode === "none") return [];
    if (isRemoteNode) {
      return applyModelPolicy(p.all_models, p.selection);
    }
    if (accountId) {
      if (quotaLoaded) {
        const acc = usableAccountsOf(pluginName).find((a) => a.account.id === accountId);
        if (!acc) return [];
        return applyModelPolicy(catalogModels(p, [acc], accountId), p.selection);
      }
      const existing = accounts.find((a) => a.account.provider === pluginName && a.account.id === accountId);
      if (existing && !isAccountUsable(existing)) return [];
      return applyModelPolicy(catalogModels(p, accounts, accountId), p.selection);
    }
    if (quotaLoaded) {
      const usable = usableAccountsOf(pluginName);
      if (usable.length === 0) return [];
      return applyModelPolicy(uniqueModelsAcrossAccounts(p, usable), p.selection);
    }
    return applyModelPolicy(catalogModels(p, accounts), p.selection);
  };

  const usablePlugins: PluginInfo[] = [];
  for (const p of plugins) {
    const projectedModels = modelsFor(p.name);
    if (projectedModels.length === 0) continue;
    usablePlugins.push({ ...p, models: projectedModels });
  }
  const usableByName = new Map(usablePlugins.map((p) => [p.name, p]));

  const isValidChoice = (choice: Choice | undefined): boolean => {
    if (!choice || !choice.plugin || !choice.model) return false;
    const p = usableByName.get(choice.plugin);
    if (!p) return false;
    if (choice.account) {
      if (isRemoteNode) return false;
      if (quotaLoaded && !usableAccountsOf(choice.plugin).some((a) => a.account.id === choice.account)) {
        return false;
      }
      return modelsFor(choice.plugin, choice.account).includes(choice.model);
    }
    return p.models.includes(choice.model);
  };

  const defaultChoice = (): Choice | undefined => {
    const first = usablePlugins[0];
    if (!first) return undefined;
    const usable = usableAccountsOf(first.name);
    if (!isRemoteNode && usable.length > 1) {
      const preferred = preferredAccount(usable);
      const ordered = preferred ? [preferred, ...usable.filter((a) => a !== preferred)] : usable;
      for (const acc of ordered) {
        const accModels = modelsFor(first.name, acc.account.id);
        if (accModels.length > 0) {
          return { plugin: first.name, model: accModels[0], account: acc.account.id };
        }
      }
    }
    return { plugin: first.name, model: first.models[0] };
  };

  const emptyReason: EmptyModelReason = (() => {
    if (usablePlugins.length > 0) return null;
    const relevant = plugins.filter((p) => p.name !== "external");
    const hasClosedRunnable = relevant.some((p) => {
      if (!isPluginRunnable(p, accounts, isRemoteNode, quotaLoaded)) return false;
      if (p.selection.mode === "none") return true;
      const catalog = isRemoteNode
        ? p.all_models
        : quotaLoaded
          ? uniqueModelsAcrossAccounts(p, usableAccountsOf(p.name))
          : catalogModels(p, accounts);
      return catalog.length > 0 && applyModelPolicy(catalog, p.selection).length === 0;
    });
    if (hasClosedRunnable) return "all_models_closed";
    if (!isRemoteNode && quotaLoaded && relevant.some((p) => hasUsableCli(p))) {
      return "no_login";
    }
    return "no_cli";
  })();

  return {
    usablePlugins,
    usableAccountsOf,
    modelsFor,
    isValidChoice,
    defaultChoice,
    emptyReason,
  };
}

/** Human-readable Chinese notice for an empty model projection. */
export function emptyReasonMessage(reason: EmptyModelReason): string | undefined {
  switch (reason) {
    case "all_models_closed":
      return "已关闭全部模型，请在设置 → AI 服务中开启";
    case "no_login":
      return "请先登录账号";
    case "no_cli":
      return "暂无可用模型，请检查智能体与账号。";
    case null:
      return undefined;
  }
}
