import { useState } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { PluginInfo } from "@bindings/PluginInfo";
import { api, errorText } from "../api";
import { ErrorBox, FamilyMark, Icon, InfoTip, VendorMark } from "../components";
import { usePlugins } from "../hub";
import { groupModels, onlyModels, prettyModel, switchModels, vendorLabel } from "../lib/models";
import { cursorFamilies, usesVariantReasoning } from "../lib/reasoning";
import { VendorCliSection } from "./Agents";
import { VendorAccountsSection, useQuota } from "./Quota";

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

/** Above this many models a vendor's list is grouped by family. */
const GROUP_FROM = 12;
/** Above this many, families with nothing on start folded. */
const FOLD_FROM = 20;

/** One line of the list: a model, or (Cursor/Antigravity) every variant of one base model. */
type ModelRows = { key: string; label: string; id: string; models: string[] };

export function VendorModelsSection({
  plugin,
  accounts = [],
  onSaved,
}: {
  plugin?: PluginInfo;
  accounts?: AccountQuota[];
  onSaved: () => void;
}) {
  const [saved, setSaved] = useState<PluginInfo>();
  const [error, setError] = useState<string>();
  const [query, setQuery] = useState("");
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  const [accountFilter, setAccountFilter] = useState<string>("all");

  if (!plugin || plugin.all_models.length === 0) {
    return (
      <section className="settings-section">
        <div className="settings-head">
          <h2>模型</h2>
        </div>
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint">暂无可用模型，请先确保上方 CLI 已安装并登录账号。</span>
          </div>
        </div>
      </section>
    );
  }

  const p = saved && saved.name === plugin.name ? saved : plugin;
  const all = p.all_models;
  const on = new Set(p.models);
  const allOn = !p.shown;
  const needle = query.trim().toLowerCase();
  const cursor = usesVariantReasoning(p.name);
  const allRows: ModelRows[] = cursor
    ? cursorFamilies(all).map((f) => ({ key: f.base, label: prettyModel(f.base), id: f.base, models: f.variants }))
    : all.map((m) => ({ key: m, label: prettyModel(m), id: m, models: [m] }));
  const selectedAccount = accounts.length > 1 ? accounts.find((a) => a.account.id === accountFilter) : undefined;
  const selectedAccountModelIds = selectedAccount
    ? new Set(selectedAccount.models.map((m) => m.id))
    : undefined;
  const rows = selectedAccountModelIds
    ? allRows.filter((r) => r.models.some((m) => selectedAccountModelIds.has(m)))
    : allRows;
  const byKey = new Map(rows.map((r) => [r.key, r]));
  const matches = (m: string) => !needle || m.toLowerCase().includes(needle) || prettyModel(m).toLowerCase().includes(needle);
  const matchesRow = (r: ModelRows) => matches(r.key) || r.models.some(matches);
  const checked = (r: ModelRows) => r.models.every((m) => on.has(m));
  const shown = rows.filter(matchesRow);
  const onRows = rows.filter(checked);

  async function save(next: string[] | null | undefined) {
    setError(undefined);
    if (next === undefined) {
      setError("至少要留一个模型。");
      return;
    }
    try {
      setSaved(await api.setPluginModels(p.name, next));
      onSaved();
    } catch (err) {
      setError(errorText(err));
    }
  }

  const toggle = (r: ModelRows) => void save(switchModels(all, on, r.models, !checked(r)));

  const offAmongShown = shown.filter((r) => !checked(r)).length;
  const onlyShown = shown.length === onRows.length && shown.every(checked);
  const families = (rows.length > GROUP_FROM ? groupModels(rows.map((r) => r.key)) : []).map((f) => ({
    ...f,
    rows: f.models.map((k) => byKey.get(k)!),
  }));
  const grouped = families.length > 1;
  const row = (r: ModelRows) => (
    <ModelRow
      key={r.key}
      label={r.label}
      model={r.id}
      checked={checked(r)}
      last={checked(r) && onRows.length === 1}
      isDefault={r.models.includes(p.models[0])}
      onToggle={() => toggle(r)}
    />
  );

  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2 className="title-with-tip">
          模型
          {p.models_pinned && (
            <InfoTip text={`列表已在 config.toml 的 [plugins.${p.name}] models 中固定，仅可在其中勾选。`} />
          )}
        </h2>
        <span className="chip">{cursor || selectedAccountModelIds ? `${onRows.length} / ${rows.length}` : `${on.size} / ${all.length}`}</span>
        <span className="spacer" />
        {needle ? (
          <>
            {offAmongShown > 0 && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(switchModels(all, on, shown.flatMap((r) => r.models), true))}
                title="把搜到的模型都打开，其余不动"
              >
                打开这 {shown.length} 个
              </button>
            )}
            {shown.length > 0 && !onlyShown && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(onlyModels(all, shown.flatMap((r) => r.models)))}
                title="只留搜到的模型，其余全部关闭"
              >
                只留这 {shown.length} 个
              </button>
            )}
          </>
        ) : (
          <>
            {!allOn && rows.length > 0 && (
              <button type="button" className="ghost small" onClick={() => void save(null)}>
                全部打开
              </button>
            )}
            {rows.length > 0 && (cursor ? onRows.length > 1 : on.size > 1) && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(cursor ? onlyModels(all, rows[0].models) : [p.models[0]])}
                title="只留第一个，再逐个打开想要的"
              >
                只留第一个
              </button>
            )}
          </>
        )}
      </div>
      {accounts.length > 1 && (
        <div className="model-account-pills" role="group" aria-label="按账号筛选模型">
          <button
            type="button"
            className={`model-account-pill${!selectedAccount ? " active" : ""}`}
            onClick={() => setAccountFilter("all")}
          >
            <span>全部</span>
            <span className="muted small">{allRows.length}</span>
          </button>
          {accounts.map((a) => {
            const active = selectedAccount?.account.id === a.account.id;
            return (
              <button
                key={a.account.id}
                type="button"
                className={`model-account-pill${active ? " active" : ""}`}
                title={[a.status.email, a.account.id].filter(Boolean).join(" · ")}
                onClick={() => setAccountFilter(a.account.id)}
              >
                <span>{a.account.label || a.account.id}</span>
                <span className="muted small">{a.models.length}</span>
              </button>
            );
          })}
        </div>
      )}
      {allRows.length > 8 && (
        <label className="settings-search">
          <Icon name="search" size={14} />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="搜索模型" aria-label="搜索模型" />
        </label>
      )}
      <ErrorBox error={error} />
      {!shown.length ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint">
              {selectedAccount && selectedAccount.models.length === 0
                ? "该账号尚未返回模型列表，请先确认已登录。"
                : "没有匹配的模型。"}
            </span>
          </div>
        </div>
      ) : grouped ? (
        <div className="setting-card model-families">
          {families.map((f) => {
            const visible = f.rows.filter(matchesRow);
            if (!visible.length) return null;
            const count = f.rows.filter(checked).length;
            const full = count === f.rows.length;
            const folded = needle ? false : (folds[f.key] ?? (rows.length > FOLD_FROM && count === 0));
            const flip = () => setFolds((s) => ({ ...s, [f.key]: !folded }));
            return (
              <div key={f.key} className="model-family">
                <div className="model-family-head">
                  <button type="button" className="model-family-name" aria-expanded={!folded} onClick={flip} disabled={!!needle}>
                    <Icon name={folded ? "chevronRight" : "chevron"} size={14} />
                    <FamilyMark familyKey={f.key} size={14} />
                    <span className="setting-label">{f.label}</span>
                    <span className={`chip small ${count ? "" : "muted"}`}>
                      {count} / {f.rows.length}
                    </span>
                  </button>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={full ? true : count ? "mixed" : false}
                    aria-label={`${full ? "关闭" : "打开"} ${f.label} 全部 ${f.rows.length} 个模型`}
                    className={`toggle ${full ? "on" : count ? "mixed" : ""}`}
                    title={full ? "整组关闭" : "整组打开"}
                    onClick={() => void save(switchModels(all, on, f.rows.flatMap((r) => r.models), !full))}
                  >
                    <span />
                  </button>
                </div>
                {!folded && <div className="model-grid">{visible.map(row)}</div>}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="setting-card model-grid">{shown.map(row)}</div>
      )}
    </section>
  );
}

function ModelRow({
  label,
  model,
  checked,
  last,
  isDefault,
  onToggle,
}: {
  label: string;
  model: string;
  checked: boolean;
  last: boolean;
  isDefault: boolean;
  onToggle: () => void;
}) {
  return (
    <div className="setting-line">
      <div className="model-name">
        <div className="setting-label">
          {label}
          {isDefault && <span className="chip small">默认</span>}
        </div>
        <div className="setting-hint mono">{model}</div>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={`${checked ? "关闭" : "打开"} ${model}`}
        className={`toggle ${checked ? "on" : ""}`}
        disabled={last}
        title={last ? "至少留一个" : undefined}
        onClick={onToggle}
      >
        <span />
      </button>
    </div>
  );
}
