// 设置 → AI 服务: scannable Apple-style list of services with semantic status dots,
// account/model summaries, and direct action pills for the active host.

import { useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { ErrorBox, VendorMark } from "../ui";
import { usePlugins } from "../state/hub";
import { vendorLabel } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { useHosts } from "../lib/useHosts";
import { Dot } from "../ui/Dot";
import { VendorCliSection } from "./services/VendorCliSection";
import { VendorAccountsSection } from "./Quota";
import { VendorModelsSection } from "./services/VendorModelsSection";
import { buildServiceRowInfo, type ServiceTab } from "./services/serviceRows";
import styles from "./services/Services.module.css";
import "./Settings.module.css";
import "./Network.module.css";

export { VendorModelsSection };

const DETAIL_TABS: { key: ServiceTab; label: string }[] = [
  { key: "cli", label: "CLI 引擎" },
  { key: "accounts", label: "账号" },
  { key: "models", label: "模型" },
];

/**
 * Unified AI Services configuration view (`设置 → AI 服务`): scannable service rows with direct
 * quick actions, and the chosen service's CLI / accounts / models tabs underneath.
 */
export function ServicesPage() {
  const { activeHost, isMultiHost } = useHosts();
  const plugins = usePlugins();
  const quota = useQuota();
  const [selected, setSelected] = useState<string>();
  const [tab, setTab] = useState<ServiceTab>("models");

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

  const hostScope = isMultiHost && activeHost ? <p className="muted small">当前主机：{activeHost.name}</p> : null;

  if (!vendors.length) {
    return (
      <div className="services-page">
        {hostScope}
        <ErrorBox error={plugins.error ?? quota.error} />
        {!plugins.data && !plugins.error && <p className="ca-pg-quiet">正在加载</p>}
      </div>
    );
  }

  const activeVendor = selected && vendors.includes(selected) ? selected : undefined;
  const activePlugin = pluginList.find((p) => p.name === activeVendor);
  const activeAccounts = allAccounts.filter((a) => a.account.provider === activeVendor);
  const activeInfo = activeVendor ? buildServiceRowInfo(activePlugin, activeAccounts) : undefined;
  const openVendor = (vendor: string, nextTab: ServiceTab) => {
    setSelected(vendor);
    setTab(nextTab);
  };

  return (
    <div className="services-page">
      {hostScope}
      <ErrorBox error={plugins.error ?? quota.error} />
      {/* The list is the service picker (retains service-tabs hook). */}
      <div className={`ca-svc service-tabs ${styles.table}`} role="list" aria-label="AI 服务">
        {vendors.map((v) => {
          const plugin = pluginList.find((p) => p.name === v);
          const accounts = allAccounts.filter((a) => a.account.provider === v);
          const info = buildServiceRowInfo(plugin, accounts);
          const open = v === activeVendor;
          const toggle = () => {
            if (open) setSelected(undefined);
            else openVendor(v, info.defaultTab);
          };

          return (
            <div key={v} className={`ca-svc-row ${styles.row}${open ? " on" : ""}`} role="listitem" onClick={toggle}>
              <div className={styles.main}>
                <VendorMark plugin={v} size={22} />
                <div className={styles.identity}>
                  <div className={styles.titleLine}>
                    <button
                      type="button"
                      className={styles.openBtn}
                      aria-expanded={open}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggle();
                      }}
                    >
                      {vendorLabel(v)}
                    </button>
                    {info.trouble && <Dot status="bad" label={info.trouble} />}
                  </div>
                  <div className={styles.summary} title={info.summaryTitle}>
                    {info.summaryText}
                  </div>
                </div>
              </div>

              <div className={styles.trail}>
                <span
                  className={`${styles.status}${info.dotStatus === "idle" ? ` ${styles.statusMuted}` : ""}`}
                  title={info.statusHint}
                >
                  <Dot status={info.dotStatus} label={info.statusWord} />
                  <span>{info.statusWord}</span>
                </span>

                {info.quickAction && (
                  <button
                    type="button"
                    className={`${styles.actionPill}${info.dotStatus === "wait" ? ` ${styles.actionPillWarn}` : ""}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      openVendor(v, info.quickAction!.tab);
                    }}
                  >
                    {info.quickAction.label}
                  </button>
                )}

                {open ? (
                  <ChevronDown size={15} className={styles.chev} aria-hidden="true" />
                ) : (
                  <ChevronRight size={15} className={styles.chev} aria-hidden="true" />
                )}
              </div>
            </div>
          );
        })}
      </div>

      {activeVendor && (
        <section className={`ca-svc-detail ${styles.detail}`} aria-label={`${vendorLabel(activeVendor)} 管理`}>
          <div className={styles.detailHead}>
            <h2 className="ca-svc-detail-title">
              <VendorMark plugin={activeVendor} size={18} />
              {vendorLabel(activeVendor)}
            </h2>
            <div className={`segmented ${styles.tabs}`} role="tablist" aria-label={`${vendorLabel(activeVendor)} 配置分类`}>
              {DETAIL_TABS.map((t) => {
                const active = tab === t.key;
                const badge =
                  t.key === "accounts" && activeAccounts.length > 0
                    ? `${activeAccounts.length}`
                    : t.key === "models" && activeInfo && activeInfo.allModelsCount > 0
                      ? `${activeInfo.enabledModelsCount}/${activeInfo.allModelsCount}`
                      : undefined;
                return (
                  <button
                    key={t.key}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    className={active ? "active" : ""}
                    onClick={() => setTab(t.key)}
                  >
                    <span>{t.label}</span>
                    {badge && <span className={styles.tabCount}>{badge}</span>}
                  </button>
                );
              })}
            </div>
          </div>

          {tab === "cli" && (
            <VendorCliSection key={`cli-${activeVendor}`} pluginName={activeVendor} hasAccounts={activeAccounts.length > 0} />
          )}
          {tab === "accounts" && (
            <VendorAccountsSection key={`accounts-${activeVendor}`} provider={activeVendor} />
          )}
          {tab === "models" && (
            <VendorModelsSection
              key={`models-${activeVendor}`}
              plugin={activePlugin}
              accounts={activeAccounts}
              onSaved={plugins.reload}
              onRefresh={quota.reload}
            />
          )}
        </section>
      )}
    </div>
  );
}
