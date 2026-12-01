// 设置 → AI 服务: scannable Apple-style list of services with semantic status dots,
// account/model summaries, and direct action pills. When remote nodes exist, includes a clean
// node selector bar (`本机中心` | remote nodes) to inspect remote CLIs and models.

import { useState } from "react";
import type { PluginInfo } from "@bindings/PluginInfo";
import { ChevronDown, ChevronRight } from "lucide-react";
import { ErrorBox, VendorMark } from "../components";
import { vendorLabel } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { useHosts } from "../lib/useHosts";
import { useNodePlugins, useNodes } from "../nodes";
import { Dot } from "../ui/Dot";
import { VendorCliSection } from "./Agents";
import { VendorAccountsSection } from "./Quota";
import { VendorModelsSection } from "./services/VendorModelsSection";
import { buildServiceRowInfo, type ServiceTab } from "./services/serviceRows";
import styles from "./services/Services.module.css";
import "../usage.css";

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
  const nodes = useNodes();
  const remoteNodes = (nodes.data ?? []).filter((n) => !n.local);
  const [selectedNodeId, setSelectedNodeId] = useState<string>("");
  const activeNode = remoteNodes.find((n) => n.id === selectedNodeId);
  const activeNodeId = activeNode ? activeNode.id : "";
  const isRemote = Boolean(activeNodeId);

  const plugins = useNodePlugins(activeNodeId);
  const quota = useQuota();
  const [selected, setSelected] = useState<string>();
  const [tab, setTab] = useState<ServiceTab>("models");

  const pluginList = (plugins.data ?? []).filter((p) => p.name !== "external" && (p.cli || p.all_models.length > 0));
  const allAccounts = isRemote ? [] : (quota.data?.accounts ?? []);
  const vendors: string[] = [];
  const seen = new Set<string>();
  const addVendor = (name: string) => {
    if (!name || name === "external" || seen.has(name)) return;
    seen.add(name);
    vendors.push(name);
  };
  for (const p of pluginList) addVendor(p.name);
  if (!isRemote) {
    for (const p of quota.data?.providers ?? []) addVendor(p);
    for (const a of allAccounts) addVendor(a.account.provider);
  }

  const nodeSelector = remoteNodes.length > 0 && (
    <div className={styles.nodeBar}>
      <div className={`segmented ${styles.nodeSegmented}`} role="tablist" aria-label="选择节点">
        <button
          type="button"
          role="tab"
          aria-selected={!isRemote}
          className={!isRemote ? "active" : ""}
          onClick={() => setSelectedNodeId("")}
        >
          本机中心
        </button>
        {remoteNodes.map((n) => {
          const active = activeNodeId === n.id;
          return (
            <button
              key={n.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={active ? "active" : ""}
              title={`${n.name} · ${n.online ? "在线" : "离线"}`}
              onClick={() => setSelectedNodeId(n.id)}
            >
              <Dot status={n.online ? "ok" : "idle"} label={n.online ? "在线" : "离线"} />
              <span>{n.name}</span>
            </button>
          );
        })}
      </div>
      {isRemote && (
        <span className={styles.remoteNote}>
          {activeNode?.online ? "远程节点只读视图（账号在「本机中心」管理）" : "节点离线 · 显示上次同步状态（只读）"}
        </span>
      )}
    </div>
  );

  const hostScope = isMultiHost && activeHost ? <p className="muted small">当前主机：{activeHost.name}</p> : null;

  if (!vendors.length) {
    return (
      <div className="services-page">
        {hostScope}
        {nodeSelector}
        <ErrorBox error={plugins.error ?? (isRemote ? undefined : quota.error)} />
        {!plugins.data && !plugins.error && <p className="ca-pg-quiet">正在加载</p>}
        {plugins.data && !plugins.error && isRemote && (
          <p className="setting-hint">
            {activeNode?.online ? "该远程节点尚未上报任何 CLI 或模型。" : "该远程节点当前离线，暂无可展示的同步记录。"}
          </p>
        )}
      </div>
    );
  }

  const activeVendor = selected && vendors.includes(selected) ? selected : undefined;
  const activePlugin = pluginList.find((p) => p.name === activeVendor);
  const activeAccounts = allAccounts.filter((a) => a.account.provider === activeVendor);
  const activeInfo = activeVendor ? buildServiceRowInfo(activePlugin, activeAccounts, { remote: isRemote }) : undefined;
  const visibleTabs = isRemote ? DETAIL_TABS.filter((t) => t.key !== "accounts") : DETAIL_TABS;
  const effectiveTab: ServiceTab = isRemote && tab === "accounts" ? "models" : tab;
  const openVendor = (vendor: string, nextTab: ServiceTab) => {
    setSelected(vendor);
    setTab(nextTab);
  };

  return (
    <div className="services-page">
      {hostScope}
      {nodeSelector}
      <ErrorBox error={plugins.error ?? (isRemote ? undefined : quota.error)} />
      {/* The list is the service picker (retains service-tabs hook). */}
      <div className={`ca-svc service-tabs ${styles.table}`} role="list" aria-label="AI 服务">
        {vendors.map((v) => {
          const plugin = pluginList.find((p) => p.name === v);
          const accounts = allAccounts.filter((a) => a.account.provider === v);
          const info = buildServiceRowInfo(plugin, accounts, { remote: isRemote });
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
              {visibleTabs.map((t) => {
                const active = effectiveTab === t.key;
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

          {effectiveTab === "cli" && (
            isRemote ? (
              <RemoteCliCard plugin={activePlugin} vendor={activeVendor} nodeName={activeNode?.name ?? activeNodeId} />
            ) : (
              <VendorCliSection key={`cli-${activeVendor}`} pluginName={activeVendor} hasAccounts={activeAccounts.length > 0} />
            )
          )}
          {!isRemote && effectiveTab === "accounts" && (
            <VendorAccountsSection key={`accounts-${activeVendor}`} provider={activeVendor} />
          )}
          {effectiveTab === "models" && (
            isRemote ? (
              <VendorModelsSection
                key={`models-${activeNodeId}-${activeVendor}`}
                plugin={activePlugin}
                accounts={activeAccounts}
                readOnly
                onSaved={plugins.reload}
              />
            ) : (
              <VendorModelsSection
                key={`models-${activeVendor}`}
                plugin={activePlugin}
                accounts={activeAccounts}
                onSaved={plugins.reload}
                onRefresh={quota.reload}
              />
            )
          )}
        </section>
      )}
    </div>
  );
}

function RemoteCliCard({ plugin, vendor, nodeName }: { plugin?: PluginInfo; vendor: string; nodeName: string }) {
  const cli = plugin?.cli;
  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>CLI 引擎</h2>
        <span className="chip small muted">只读 · {nodeName}</span>
      </div>
      <div className="setting-card">
        {!cli ? (
          <div className="setting-line">
            <span className="setting-hint">这个服务不用装 CLI</span>
          </div>
        ) : (
          <div className="setting-line cli-line">
            <div className="model-name">
              <div className="setting-label cli-title">
                <VendorMark plugin={vendor} size={16} />
                <span className="cli-name">{vendorLabel(vendor)}</span>
                {cli.installed && <span className="cli-version">{cli.version ?? "版本未知"}</span>}
              </div>
              <div className="setting-hint">
                {!cli.installed
                  ? "未安装"
                  : cli.below_minimum
                    ? `版本过旧（需 ${cli.min_version} 以上）`
                    : cli.path || "已安装"}
              </div>
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
