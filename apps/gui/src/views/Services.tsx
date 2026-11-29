// 设置 → AI 服务 (docs/design/v4/README.md §2.5): one row per service with its account and one
// state word (可用 / 要登录 / 没装); a red dot carries a problem in its hover text. Quota lives on
// 用量. Choosing a row opens that service's management below the table: the CLI, its accounts
// (add, log in, self-check, remove; a relay shows there) and its models.

import { useState } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { PluginInfo } from "@bindings/PluginInfo";
import { ChevronDown, ChevronRight } from "lucide-react";
import { ErrorBox, VendorMark } from "../components";
import { usePlugins } from "../hub";
import { vendorLabel } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { VendorCliSection } from "./Agents";
import { VendorAccountsSection } from "./Quota";
import { ApiOverrideNotice } from "./services/ApiOverrideNotice";
import { VendorModelsSection } from "./services/VendorModelsSection";
import "../usage.css";

export { VendorModelsSection };

type ServiceTone = "ok" | "warn" | "off";

function vendorReadiness(plugin: PluginInfo | undefined, accounts: AccountQuota[]): ServiceTone {
  const cliInstalled = Boolean(plugin?.cli?.installed);
  const cliUsable = Boolean(plugin?.cli?.installed && !plugin.cli.below_minimum);
  const hasHealthy = accounts.some((a) => a.status.logged_in && !a.at_risk);
  if (cliUsable && hasHealthy) return "ok";
  if (cliInstalled || accounts.length > 0) return "warn";
  return "off";
}

/** The account a row speaks for: a healthy login first, then any login, then the first. */
function leadAccount(accounts: AccountQuota[]): AccountQuota | undefined {
  return accounts.find((a) => a.status.logged_in && !a.at_risk && !a.egress_block) ?? accounts.find((a) => a.status.logged_in) ?? accounts[0];
}

/** The row's state word. A CLI that is missing reads 没装; a service without a usable login, 要登录. */
function serviceState(plugin: PluginInfo | undefined, accounts: AccountQuota[]): { word: string; tone: ServiceTone } {
  const cli = plugin?.cli;
  if ((cli && !cli.installed) || (!plugin && !accounts.length)) return { word: "没装", tone: "off" };
  if (!accounts.some((a) => a.status.logged_in && !a.at_risk)) return { word: "要登录", tone: "warn" };
  return { word: "可用", tone: "ok" };
}

/**
 * Unified AI Services configuration view (`设置 → AI 服务`): the table of services, and the
 * chosen service's CLI + accounts + models under it.
 */
export function ServicesPage() {
  const plugins = usePlugins();
  const quota = useQuota();
  const [selected, setSelected] = useState<string>();

  const pluginList = (plugins.data ?? []).filter((p) => p.name !== "external" && (p.cli || p.all_models.length > 0));
  const allAccounts = quota.data?.accounts ?? [];
  const vendors: string[] = [];
  const seen = new Set<string>();
  const addVendor = (name: string) => {
    if (!name || name === "external" || seen.has(name)) return;
    seen.add(name);
    vendors.push(name);
  };
  for (const p of pluginList) addVendor(p.name);
  for (const p of quota.data?.providers ?? []) addVendor(p);
  for (const a of allAccounts) addVendor(a.account.provider);

  if (!vendors.length) {
    return (
      <div className="services-page">
        <ErrorBox error={plugins.error ?? quota.error} />
        {!plugins.data && !plugins.error && <p className="ca-pg-quiet">正在加载</p>}
      </div>
    );
  }

  const activeVendor = selected && vendors.includes(selected) ? selected : undefined;
  const activePlugin = pluginList.find((p) => p.name === activeVendor);
  const activeAccounts = allAccounts.filter((a) => a.account.provider === activeVendor);

  return (
    <div className="services-page">
      <ErrorBox error={plugins.error ?? quota.error} />
      {/* The table is the service picker (formerly a row of service-tabs). */}
      <div className="ca-svc service-tabs" role="table" aria-label="AI 服务">
        <div className="ca-svc-head" role="row">
          <span role="columnheader">服务</span>
          <span role="columnheader">账号</span>
          <span role="columnheader">状态</span>
        </div>
        {vendors.map((v) => {
          const plugin = pluginList.find((p) => p.name === v);
          const accounts = allAccounts.filter((a) => a.account.provider === v);
          const lead = leadAccount(accounts);
          const tone = vendorReadiness(plugin, accounts);
          const state = serviceState(plugin, accounts);
          const oldCli = plugin?.cli?.installed && plugin.cli.below_minimum ? "CLI 版本太旧，要更新" : undefined;
          const trouble = accounts.map((a) => a.at_risk ?? a.egress_block).find(Boolean) ?? oldCli;
          const open = v === activeVendor;
          const others = accounts.filter((a) => a !== lead);
          const toggle = () => setSelected(open ? undefined : v);
          const who = lead ? (lead.status.email ?? lead.account.label ?? lead.account.id) : "—";
          return (
            <div key={v} className={`ca-svc-row${open ? " on" : ""}`} role="row" onClick={toggle}>
              <span className="ca-svc-name" role="cell">
                <VendorMark plugin={v} size={22} />
                <button
                  type="button"
                  className="ca-svc-open"
                  aria-expanded={open}
                  title={tone === "ok" ? undefined : tone === "warn" ? "CLI 或账号还需要处理" : "未配置"}
                  onClick={(e) => {
                    e.stopPropagation();
                    toggle();
                  }}
                >
                  {vendorLabel(v)}
                </button>
                {trouble && <span className="v3-dot back" title={trouble} aria-label={trouble} />}
                {open ? <ChevronDown size={15} className="ca-svc-chev" aria-hidden="true" /> : <ChevronRight size={15} className="ca-svc-chev" aria-hidden="true" />}
              </span>
              <span className="ca-svc-cell" role="cell" data-label="账号" title={others.length ? [who, ...others.map((a) => a.status.email ?? a.account.label ?? a.account.id)].join("\n") : undefined}>
                <span className="ca-svc-trunc" title={who}>{who}</span>
                {others.length > 0 && <span className="ca-svc-more">+{others.length}</span>}
              </span>
              <span className="ca-svc-cell" role="cell" data-label="状态">
                <span className={state.tone === "ok" ? "ca-svc-trunc" : "ca-svc-trunc ca-svc-off"}>{state.word}</span>
              </span>
            </div>
          );
        })}
      </div>

      {activeVendor && (
        <section className="ca-svc-detail" aria-label={`${vendorLabel(activeVendor)} 管理`}>
          <h2 className="ca-svc-detail-title">
            <VendorMark plugin={activeVendor} size={18} />
            {vendorLabel(activeVendor)}
          </h2>
          <VendorCliSection key={`cli-${activeVendor}`} pluginName={activeVendor} hasAccounts={activeAccounts.length > 0} />
          <ApiOverrideNotice accounts={activeAccounts} />
          <VendorAccountsSection key={`accounts-${activeVendor}`} provider={activeVendor} />
          <VendorModelsSection key={`models-${activeVendor}`} plugin={activePlugin} accounts={activeAccounts} onSaved={plugins.reload} />
        </section>
      )}
    </div>
  );
}
