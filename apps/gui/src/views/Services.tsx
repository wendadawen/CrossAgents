import { useState } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { PluginInfo } from "@bindings/PluginInfo";
import { ErrorBox, VendorMark } from "../components";
import { usePlugins } from "../hub";
import { vendorLabel } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { VendorCliSection } from "./Agents";
import { VendorAccountsSection } from "./Quota";
import { ApiOverrideNotice } from "./services/ApiOverrideNotice";
import { VendorModelsSection } from "./services/VendorModelsSection";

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

/**
 * Unified AI Services configuration view (`设置 → AI 服务`), organized by vendor:
 * top vendor tabs switch between CLI Engine + Accounts + Available Models.
 */
export function ServicesPage() {
  const plugins = usePlugins();
  const quota = useQuota();
  const [selected, setSelected] = useState<string>();

  const pluginList = (plugins.data ?? []).filter(
    (p) => p.name !== "external" && (p.cli || p.all_models.length > 0),
  );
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

  const toneOf = (vendor: string): ServiceTone =>
    vendorReadiness(
      pluginList.find((p) => p.name === vendor),
      allAccounts.filter((a) => a.account.provider === vendor),
    );

  const activeVendor =
    selected && vendors.includes(selected)
      ? selected
      : (vendors.find((v) => toneOf(v) === "ok") ??
        vendors.find((v) => toneOf(v) === "warn") ??
        vendors[0]);

  if (!vendors.length) {
    return (
      <div className="services-page">
        <ErrorBox error={plugins.error ?? quota.error} />
        {!plugins.data && !plugins.error ? (
          <p className="setting-hint">正在加载 AI 服务…</p>
        ) : (
          <p className="setting-hint">暂无可用服务。</p>
        )}
      </div>
    );
  }

  const activePlugin = pluginList.find((p) => p.name === activeVendor);
  const activeAccounts = allAccounts.filter((a) => a.account.provider === activeVendor);

  return (
    <div className="services-page">
      <div className="service-tabs" role="tablist" aria-label="选择 AI 服务">
        {vendors.map((v) => {
          const active = v === activeVendor;
          const tone = toneOf(v);
          return (
            <button
              key={v}
              type="button"
              role="tab"
              aria-selected={active}
              className={`service-tab${active ? " active" : ""}`}
              onClick={() => setSelected(v)}
            >
              <VendorMark plugin={v} size={15} />
              <span>{vendorLabel(v)}</span>
              <span className={`service-tab-dot ${tone}`} aria-hidden="true" />
            </button>
          );
        })}
      </div>

      {activeVendor && (
        <>
          <VendorCliSection
            key={`cli-${activeVendor}`}
            pluginName={activeVendor}
            hasAccounts={activeAccounts.length > 0}
          />
          <ApiOverrideNotice accounts={activeAccounts} />
          <VendorAccountsSection key={`accounts-${activeVendor}`} provider={activeVendor} />
          <VendorModelsSection
            key={`models-${activeVendor}`}
            plugin={activePlugin}
            accounts={activeAccounts}
            onSaved={plugins.reload}
          />
        </>
      )}
    </div>
  );
}
