import { useMemo, useRef, useState } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { ModelSelection } from "@bindings/ModelSelection";
import type { PluginInfo } from "@bindings/PluginInfo";
import { errorText } from "../../lib/apiClient";
import { refreshPluginCatalog, setVendorPluginModels } from "./useVendorActions";
import { ErrorBox, Icon, InfoTip } from "../../ui";
import { FamilyMark } from "../../ui/Marks";
import { groupModels, prettyModel } from "../../lib/models";
import {
  resolvedEnabledSet,
  selectAll,
  selectNone,
  selectOnly,
  toggleModels,
} from "../../lib/modelSelection";
import { cursorFamilies, usesVariantReasoning } from "../../lib/reasoning";
import { SettingRow } from "../../ui/SettingRow";
import settingsStyles from "../Settings.module.css";
import servicesStyles from "./Services.module.css";

/** Above this many models a vendor's list is grouped by family. */
const GROUP_FROM = 12;
/** Above this many, families with nothing on start folded. */
const FOLD_FROM = 20;

/** One line of the list: a model, or (Cursor/Antigravity) every variant of one base model. */
type ModelRows = { key: string; label: string; id: string; models: string[] };

export function VendorModelsSection({
  plugin,
  accounts = [],
  readOnly = false,
  onSaved,
  onRefresh,
}: {
  plugin?: PluginInfo;
  accounts?: AccountQuota[];
  readOnly?: boolean;
  onSaved: () => Promise<void> | void;
  onRefresh?: () => Promise<void> | void;
}) {
  const [optimisticSelection, setOptimisticSelection] = useState<ModelSelection>();
  const saveSeqRef = useRef(0);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string>();
  const [query, setQuery] = useState("");
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  const initialFoldsRef = useRef<Record<string, boolean>>({});
  const [accountFilter, setAccountFilter] = useState<string>("all");
  const lastModelsRef = useRef<{ plugin: string; models: string[] } | null>(null);

  // Rely cleanly on `plugin.all_models` (unioned with live `account.models` when not pinned).
  // Never mix static/preset models; keep prior models visible while `refreshing` (SWR).
  const computedAll = useMemo(() => {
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
  }, [plugin, accounts]);

  if (plugin && computedAll.length > 0) {
    lastModelsRef.current = { plugin: plugin.name, models: computedAll };
  }
  const all =
    computedAll.length > 0
      ? computedAll
      : refreshing && plugin && lastModelsRef.current?.plugin === plugin.name
        ? lastModelsRef.current.models
        : computedAll;

  async function refreshModels() {
    if (!plugin || refreshing || readOnly) return;
    setRefreshing(true);
    setError(undefined);
    try {
      await refreshPluginCatalog(plugin.name);
      await Promise.all([onSaved(), onRefresh?.()]);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setRefreshing(false);
    }
  }

  if (!plugin || all.length === 0) {
    return (
      <section className="settings-section">
        <div className="settings-head">
          <h2>模型</h2>
          {readOnly && <span className="chip small muted">只读</span>}
          {plugin && !readOnly && (
            <>
              <span className="spacer" />
              <button
                type="button"
                className="ghost small"
                disabled={refreshing}
                onClick={() => void refreshModels()}
                title="重新拉取该服务与账号返回的模型列表"
              >
                {refreshing ? "刷新中…" : "刷新模型"}
              </button>
            </>
          )}
        </div>
        <ErrorBox error={error} />
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint">
              {readOnly ? "该远程节点暂无可用模型。" : "暂无可用模型，请先登录账号或点击「刷新模型」"}
            </span>
          </div>
        </div>
      </section>
    );
  }

  const p = plugin;
  const selection = optimisticSelection ?? p.selection;
  // When backend excludes cross-protocol models by default under `selection.mode === "all"`,
  // `p.models` is a strict subset of `p.all_models`: respect `p.models` so they render unchecked.
  const serverPartialAll = !optimisticSelection && p.selection.mode === "all" && p.models.length < p.all_models.length;
  const on = serverPartialAll ? new Set(p.models) : resolvedEnabledSet(all, selection);
  const effectiveSelection: ModelSelection = serverPartialAll
    ? on.size === 0
      ? selectNone()
      : on.size === all.length
        ? selectAll()
        : { mode: "selected", models: all.filter((m) => on.has(m)) }
    : selection;
  const allOn = on.size === all.length && !serverPartialAll;
  const allOff = selection.mode === "none" || on.size === 0;
  const defaultModel = all.find((m) => on.has(m));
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

  async function save(nextSelection: ModelSelection) {
    if (readOnly) return;
    // If backend filtered cross-protocol models under `all`, persist explicit `selected` list when enabling all.
    const payload: ModelSelection =
      nextSelection.mode === "all" && p.models.length < p.all_models.length
        ? { mode: "selected", models: all }
        : nextSelection;
    setError(undefined);
    const seq = ++saveSeqRef.current;
    setOptimisticSelection(payload);
    try {
      await setVendorPluginModels(p.name, payload);
      await onSaved();
    } catch (err) {
      setError(errorText(err));
    } finally {
      if (saveSeqRef.current === seq) {
        setOptimisticSelection(undefined);
      }
    }
  }

  const toggle = (r: ModelRows) => void save(toggleModels(all, effectiveSelection, r.models, !checked(r)));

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
      isDefault={defaultModel !== undefined && r.models.includes(defaultModel)}
      disabled={readOnly}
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
        <span className="chip">{`${onRows.length} / ${rows.length}`}</span>
        {readOnly && <span className="chip small muted">只读</span>}
        <span className="spacer" />
        {!readOnly && (
          <button
            type="button"
            className="ghost small"
            disabled={refreshing}
            onClick={() => void refreshModels()}
            title="重新拉取该服务与账号返回的模型列表"
          >
            {refreshing ? "刷新中…" : "刷新模型"}
          </button>
        )}
        {!readOnly && (needle ? (
          <>
            {offAmongShown > 0 && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(toggleModels(all, effectiveSelection, shown.flatMap((r) => r.models), true))}
                title="把搜到的模型都开启，其余不动"
              >
                打开这 {shown.length} 个
              </button>
            )}
            {shown.length > 0 && !onlyShown && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(selectOnly(all, shown.flatMap((r) => r.models)))}
                title="只留搜到的模型，其余全部关闭"
              >
                只留这 {shown.length} 个
              </button>
            )}
          </>
        ) : (
          <>
            {!allOn && rows.length > 0 && (
              <button type="button" className="ghost small" onClick={() => void save(selectAll())}>
                全部开启
              </button>
            )}
            {!allOff && rows.length > 0 && (
              <button
                type="button"
                className="ghost small"
                onClick={() => void save(selectNone())}
                title="全部关闭后，新建对话中将不再显示该服务"
              >
                全部关闭
              </button>
            )}
          </>
        ))}
      </div>
      {accounts.length > 1 && (
        <div className={`model-account-pills ${servicesStyles.modelAccountPills}`} role="group" aria-label="按账号筛选模型">
          <button
            type="button"
            className={`${servicesStyles.modelAccountPill}${!selectedAccount ? ` ${servicesStyles.modelAccountPillActive}` : ""}`}
            onClick={() => setAccountFilter("all")}
          >
            <span>全部</span>
            <span className="muted small">{allRows.length}</span>
          </button>
          {accounts.map((a) => {
            const active = selectedAccount?.account.id === a.account.id;
            const modelCount = new Set(a.models.map((m) => m.id)).size;
            return (
              <button
                key={a.account.id}
                type="button"
                className={`${servicesStyles.modelAccountPill}${active ? ` ${servicesStyles.modelAccountPillActive}` : ""}`}
                title={[a.status.email, a.account.id].filter(Boolean).join(" · ")}
                onClick={() => setAccountFilter(a.account.id)}
              >
                <span>{a.account.label || a.account.id}</span>
                <span className="muted small">{modelCount}</span>
              </button>
            );
          })}
        </div>
      )}
      {allRows.length > 8 && (
        <label className={settingsStyles.settingsSearch}>
          <Icon name="search" size={14} />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="搜索模型" aria-label="搜索模型" />
        </label>
      )}
      <ErrorBox error={error} />
      {!shown.length ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint" title={selectedAccount && selectedAccount.models.length === 0 ? "先确认这个账号已登录" : undefined}>
              {selectedAccount && selectedAccount.models.length === 0
                ? "这个账号还没有返回模型"
                : "没有匹配的模型。"}
            </span>
          </div>
        </div>
      ) : grouped ? (
        <div className="setting-card">
          {families.map((f) => {
            const visible = f.rows.filter(matchesRow);
            if (!visible.length) return null;
            const count = f.rows.filter(checked).length;
            const full = count === f.rows.length;
            const foldKey = `${p.name}:${accountFilter}:${f.key}`;
            // Initialize fold state once per family so toggling off its last model never collapses it under the cursor.
            if (!(foldKey in initialFoldsRef.current)) {
              initialFoldsRef.current[foldKey] = rows.length > FOLD_FROM && count === 0;
            }
            const folded = needle ? false : (folds[foldKey] ?? initialFoldsRef.current[foldKey]);
            const flip = () => setFolds((s) => ({ ...s, [foldKey]: !folded }));
            return (
              <div key={f.key} className={settingsStyles.modelFamily}>
                <div className={settingsStyles.modelFamilyHead}>
                  <button type="button" className={settingsStyles.modelFamilyName} aria-expanded={!folded} onClick={flip} disabled={!!needle}>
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
                    title={readOnly ? "远程节点只读" : full ? "整组关闭" : "整组打开"}
                    disabled={readOnly}
                    onClick={() => void save(toggleModels(all, effectiveSelection, f.rows.flatMap((r) => r.models), !full))}
                  >
                    <span />
                  </button>
                </div>
                {!folded && <div className={settingsStyles.modelGrid}>{visible.map(row)}</div>}
              </div>
            );
          })}
        </div>
      ) : (
        <div className={`setting-card ${settingsStyles.modelGrid}`}>{shown.map(row)}</div>
      )}
    </section>
  );
}

function ModelRow({
  label,
  model,
  checked,
  isDefault,
  disabled,
  onToggle,
}: {
  label: string;
  model: string;
  checked: boolean;
  isDefault: boolean;
  disabled?: boolean;
  onToggle: () => void;
}) {
  return (
    <SettingRow
      label={
        <>
          {label}
          {isDefault && <span className="chip small">默认</span>}
        </>
      }
      hint={model}
      monoHint
    >
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={`${checked ? "关闭" : "打开"} ${model}`}
        className={`toggle ${checked ? "on" : ""}`}
        disabled={disabled}
        onClick={onToggle}
      >
        <span />
      </button>
    </SettingRow>
  );
}
