import type { AccountQuota } from "@bindings/AccountQuota";
import type { PluginInfo } from "@bindings/PluginInfo";
import { resolvedEnabledSet } from "../../lib/models.ts";
import type { Status } from "../../ui/Status.ts";

export type ServiceTab = "cli" | "accounts" | "models";

export type ServiceRowInfo = {
  dotStatus: Status;
  statusWord: string;
  statusHint?: string;
  summaryText: string;
  summaryTitle?: string;
  quickAction?: { label: string; tab: ServiceTab };
  defaultTab: ServiceTab;
  allModelsCount: number;
  enabledModelsCount: number;
  trouble?: string;
};

/** Merge vendor catalog models with per-account models unless config pins the list. */
export function mergedVendorModels(plugin: PluginInfo | undefined, accounts: readonly AccountQuota[]): string[] {
  if (!plugin) return [];
  if (plugin.models_pinned) return plugin.all_models;
  const seen = new Set<string>();
  const merged: string[] = [];
  for (const m of plugin.all_models) {
    if (!seen.has(m)) {
      seen.add(m);
      merged.push(m);
    }
  }
  for (const a of accounts) {
    for (const m of a.models) {
      if (!seen.has(m.id)) {
        seen.add(m.id);
        merged.push(m.id);
      }
    }
  }
  return merged;
}

/** The account a row speaks for: a healthy login first, then any login, then the first. */
export function leadAccount(accounts: readonly AccountQuota[]): AccountQuota | undefined {
  return (
    accounts.find((a) => a.status.logged_in && !a.at_risk && !a.egress_block) ??
    accounts.find((a) => a.status.logged_in) ??
    accounts[0]
  );
}

/** Pure view-model for a single AI service row in 设置 → AI 服务. */
export function buildServiceRowInfo(
  plugin: PluginInfo | undefined,
  accounts: readonly AccountQuota[],
  options?: { remote?: boolean },
): ServiceRowInfo {
  const remote = Boolean(options?.remote);
  const cli = plugin?.cli;
  const notInstalled = Boolean((cli && !cli.installed) || (!plugin && !accounts.length));
  const cliTooOld = Boolean(cli?.installed && cli.below_minimum);
  const hasHealthyAccount = accounts.some((a) => a.status.logged_in && !a.at_risk);
  const allModels = mergedVendorModels(plugin, accounts);
  const enabledModelsCount = plugin
    ? remote && plugin.selection.mode === "all" && plugin.models.length < plugin.all_models.length
      ? plugin.models.length
      : resolvedEnabledSet(allModels, plugin.selection).size
    : 0;

  let dotStatus: Status = "ok";
  let statusWord = remote ? (cli?.installed ? "已安装" : "可用") : "可用";
  let statusHint: string | undefined;
  let quickAction: { label: string; tab: ServiceTab } | undefined;

  if (notInstalled) {
    dotStatus = "idle";
    statusWord = "未安装";
    statusHint = "CLI 尚未安装";
    if (!remote) quickAction = { label: "安装", tab: "cli" };
  } else if (cliTooOld) {
    dotStatus = "wait";
    statusWord = "需更新";
    statusHint = "CLI 版本过旧";
    if (!remote) quickAction = { label: "更新", tab: "cli" };
  } else if (!remote && !hasHealthyAccount) {
    dotStatus = "wait";
    statusWord = "待登录";
    statusHint = "需要登录或检查账号";
    quickAction = { label: "登录", tab: "accounts" };
  }

  const lead = remote ? undefined : leadAccount(accounts);
  const others = lead ? accounts.filter((a) => a !== lead) : [];
  const leadLabel = lead ? (lead.status.email ?? lead.account.label ?? lead.account.id) : undefined;
  const accountText = leadLabel ? (others.length > 0 ? `${leadLabel} +${others.length}` : leadLabel) : undefined;
  const cliVersionText = remote && cli?.installed && cli.version ? `CLI ${cli.version}` : undefined;
  const modelText =
    enabledModelsCount > 0
      ? `已启用 ${enabledModelsCount} 个模型`
      : allModels.length > 0
        ? "未启用模型"
        : undefined;

  const summaryParts = [cliVersionText, accountText, modelText].filter(Boolean) as string[];
  const summaryText = summaryParts.length > 0 ? summaryParts.join(" · ") : (statusHint ?? "已就绪");
  const summaryTitle =
    others.length > 0 && leadLabel
      ? [leadLabel, ...others.map((a) => a.status.email ?? a.account.label ?? a.account.id)].join("\n")
      : summaryText;

  const trouble =
    accounts.map((a) => a.at_risk ?? a.egress_block).find(Boolean) ??
    (cliTooOld ? "CLI 版本太旧，要更新" : undefined);

  const defaultTab: ServiceTab = quickAction
    ? quickAction.tab
    : allModels.length > 0
      ? "models"
      : "accounts";

  return {
    dotStatus,
    statusWord,
    statusHint: trouble ?? statusHint,
    summaryText,
    summaryTitle,
    quickAction,
    defaultTab,
    allModelsCount: allModels.length,
    enabledModelsCount,
    trouble,
  };
}
