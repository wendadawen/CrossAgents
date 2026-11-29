// 设置 → AI 服务 (docs/design/v3/v3-d-set.png): one row per service with its account, how it
// logs in, where its requests leave from and what is left of its quota. Explanations live in the
// rows' hover text. Choosing a row opens that service's management below the table: the CLI,
// its accounts (add, log in, self-check, remove) and its models. No proxy address and no
// credential is ever written here: the exit is a country or 直连.

import { useState } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { RateWindow } from "@bindings/RateWindow";
import { ChevronDown, ChevronRight } from "lucide-react";
import { ErrorBox, VendorMark } from "../components";
import { usePlugins } from "../hub";
import { vendorLabel } from "../lib/models";
import { planLabel, resetText, windowLabel } from "../lib/quota";
import { useQuota } from "../lib/quotaStore";
import { VendorCliSection } from "./Agents";
import { VendorAccountsSection } from "./Quota";
import { ApiOverrideNotice } from "./services/ApiOverrideNotice";
import { withoutAddresses } from "./services/redact";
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

/** How the vendor's own login is named (AccountStatus.auth_mode). */
const AUTH_WORDS: Record<string, string> = {
  chatgpt: "ChatGPT",
  "claude.ai": "Claude 账号",
  oauth_token: "令牌",
  console: "Console",
  api_key: "API",
  api_override: "API",
  google: "Google",
  cursor: "Cursor 账号",
  personal: "个人",
  browser: "浏览器",
};

/** The account a row speaks for: a healthy login first, then any login, then the first. */
function leadAccount(accounts: AccountQuota[]): AccountQuota | undefined {
  return accounts.find((a) => a.status.logged_in && !a.at_risk && !a.egress_block) ?? accounts.find((a) => a.status.logged_in) ?? accounts[0];
}

function loginWay(a: AccountQuota | undefined, plugin: PluginInfo | undefined): { text: string; relay: boolean; off: boolean } {
  if (!a) return { text: plugin?.cli && !plugin.cli.installed ? "未安装" : "未登录", relay: false, off: true };
  if (!a.status.logged_in) return { text: "未登录", relay: false, off: true };
  const mode = a.status.auth_mode ?? "";
  const word = AUTH_WORDS[mode] ?? (mode || "已登录");
  const plan = planLabel(a.status.plan);
  return { text: plan && !word.includes(plan) ? `${word} ${plan}` : word, relay: mode === "api_override", off: false };
}

const regionNames = (() => {
  try {
    return new Intl.DisplayNames(["zh-CN"], { type: "region" });
  } catch {
    return undefined;
  }
})();

function countryName(code: string): string {
  try {
    return regionNames?.of(code.toUpperCase()) ?? code;
  } catch {
    return code;
  }
}

/** 出口: a country, 直连, or nothing known. Never the address of a proxy or an IP. */
function exitOf(a: AccountQuota | undefined): { text: string; tip?: string } {
  const e = a?.egress;
  if (!e) return { text: "—", tip: a ? "还没有确认过出口" : undefined };
  const country = e.country ? countryName(e.country) : undefined;
  if (e.via_proxy === false) return { text: "直连", tip: country ? `不经代理，出口在${country}` : "不经代理" };
  if (e.via_proxy === true) return { text: country ?? "代理", tip: country ? `经代理，出口在${country}` : "经代理，出口国家未知" };
  return { text: country ?? "—", tip: "无法确认是否经代理" };
}

/** What is left of the tightest limit, and every limit in words for the hover. */
function quotaLeft(a: AccountQuota | undefined): { percent: number; tip: string } | undefined {
  if (!a || !a.status.logged_in) return undefined;
  const windows: { group?: string; w: RateWindow }[] = [
    ...a.status.rate_limits.map((w) => ({ w })),
    ...a.status.limits.slice(1).flatMap((g) => g.windows.map((w) => ({ group: g.name ?? undefined, w }))),
  ];
  if (!windows.length) return undefined;
  const left = (w: RateWindow) =>
    w.total && w.remaining != null ? Math.round((w.remaining / w.total) * 100) : Math.round(100 - w.used_percent);
  const percent = Math.max(0, Math.min(100, Math.min(...windows.map(({ w }) => left(w)))));
  const tip = windows
    .map(({ group, w }) => {
      const reset = resetText(w.resets_at);
      return `${group ? `${group} ` : ""}${windowLabel(w)}：剩 ${left(w)}%${reset ? `，${reset}` : ""}`;
    })
    .join("\n");
  return { percent, tip: a.status.limit_reached ? `已到限额\n${tip}` : tip };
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
          <span role="columnheader">登录方式</span>
          <span role="columnheader">出口</span>
          <span role="columnheader">剩余额度</span>
        </div>
        {vendors.map((v) => {
          const plugin = pluginList.find((p) => p.name === v);
          const accounts = allAccounts.filter((a) => a.account.provider === v);
          const lead = leadAccount(accounts);
          const way = loginWay(lead, plugin);
          const exit = exitOf(lead);
          const left = quotaLeft(lead);
          const tone = vendorReadiness(plugin, accounts);
          const trouble = accounts.map((a) => a.at_risk ?? a.egress_block).find(Boolean);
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
              <span className="ca-svc-cell" role="cell" data-label="登录方式">
                <span className={way.off ? "ca-svc-trunc ca-svc-off" : "ca-svc-trunc"} title={way.text}>{way.text}</span>
                {way.relay && (
                  <span className="ca-svc-flag" title={lead?.status.note ? withoutAddresses(lead.status.note) : "模型请求经中转发出，不走订阅登录"}>
                    中转
                  </span>
                )}
              </span>
              <span className="ca-svc-cell" role="cell" data-label="出口">
                <span className={exit.text === "—" ? "ca-svc-off" : exit.tip ? "v3-tip" : undefined} title={exit.tip}>
                  {exit.text}
                </span>
              </span>
              <span className="ca-svc-cell" role="cell" data-label="剩余额度">
                {left ? (
                  <span className="ca-svc-quota" title={left.tip}>
                    <span className={`ca-meter${left.percent <= 10 ? " low" : ""}`}>
                      <i style={{ width: `${left.percent}%` }} />
                    </span>
                    {left.percent}%
                  </span>
                ) : (
                  <span className="ca-svc-off">—</span>
                )}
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
