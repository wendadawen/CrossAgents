import { useCallback, useEffect, useState } from "react";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import { RefreshCw } from "lucide-react";
import { api, errorText } from "../api";
import { ErrorBox, InfoTip, SettingLabel, VendorMark } from "../components";
import { isImeEvent } from "../lib/ime";
import {
  CN_GUARD_CANDIDATE_PROVIDERS,
  formatExitBadge,
  formatProxyOptionLabel,
  maskProxyUrl,
  providerDisplayName,
  shortProxyAddress,
} from "../lib/network";
import { planLabel } from "../lib/quota";
import { formatAccountLabel } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { useQuota } from "./Quota";

export function NetworkPage() {
  const perspective = useHubPerspective();
  const quota = useQuota();
  const [overview, setOverview] = useState<NetworkOverview>();
  const [loading, setLoading] = useState(true);
  const [probingAll, setProbingAll] = useState(false);
  const [probingId, setProbingId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  const [adding, setAdding] = useState(false);
  const [customUrl, setCustomUrl] = useState("");
  const [customLabel, setCustomLabel] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError(undefined);
    try {
      setOverview(await api.network());
    } catch (err) {
      setError(errorText(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function saveDefaultProxy(next: string | null) {
    setSaving(true);
    setError(undefined);
    try {
      const updated = await api.updateNetwork({ default_proxy: next });
      setOverview(updated);
      const probed = await api.probeNetwork({});
      setOverview(probed);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function toggleCnGuard(provider: string) {
    if (!overview) return;
    setSaving(true);
    setError(undefined);
    const active = new Set(overview.cn_guard_providers);
    if (active.has(provider)) {
      active.delete(provider);
    } else {
      active.add(provider);
    }
    try {
      setOverview(await api.updateNetwork({ cn_guard_providers: [...active] }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function saveAccountProxy(accountId: string, next: string | null) {
    setProbingId(accountId);
    setError(undefined);
    try {
      await api.setAccountEgress(accountId, { proxy: next });
      setOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function probeAll() {
    setProbingAll(true);
    setError(undefined);
    try {
      setOverview(await api.probeNetwork({}));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setProbingAll(false);
    }
  }

  async function probeOne(accountId: string) {
    setProbingId(accountId);
    setError(undefined);
    try {
      setOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function addCustomProxy(setAsDefault: boolean) {
    const url = customUrl.trim();
    if (!url) return;
    setSaving(true);
    setError(undefined);
    try {
      await api.saveEgressProxy({
        url,
        label: customLabel.trim() || undefined,
      });
      if (setAsDefault) {
        const normalized = url.includes("://") ? url : `http://${url}`;
        const next = await api.updateNetwork({ default_proxy: normalized });
        setOverview(next);
        setOverview(await api.probeNetwork({}));
      } else {
        setOverview(await api.network());
      }
      setCustomUrl("");
      setCustomLabel("");
      setAdding(false);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function removeCustomProxy(url: string) {
    setSaving(true);
    setError(undefined);
    try {
      await api.saveEgressProxy({ url, remove: true });
      if (overview?.default_proxy?.toLowerCase() === url.toLowerCase()) {
        setOverview(await api.updateNetwork({ default_proxy: null }));
      } else {
        setOverview(await api.network());
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  const defaultExitBadge = formatExitBadge(overview?.default_exit);
  const candidates = overview?.candidates ?? [];
  const customProxies = candidates.filter((c) => c.source === "custom");
  const currentDefault = overview?.default_proxy ?? "";
  const defaultHasOption =
    !currentDefault || candidates.some((c) => c.value.toLowerCase() === currentDefault.toLowerCase());
  const accounts = overview?.accounts ?? [];

  return (
    <>
      <ErrorBox error={error} />

      <section className="settings-section">
        <div className="settings-head">
          <h2>默认代理</h2>
          <div className="spacer" />
          <button
            type="button"
            className="ghost small"
            disabled={loading || probingAll}
            onClick={() => void probeAll()}
          >
            <span className="row" style={{ gap: 5 }}>
              <RefreshCw size={12} className={loading || probingAll ? "spin" : undefined} />
              <span>{probingAll ? "实测中…" : "全部测 IP"}</span>
            </span>
          </button>
        </div>

        <div className="setting-card">
          <div className="setting-line">
            <SettingLabel
              label="默认出口"
              hint="未单独指定代理的账号都按此线路走。"
            />
            <div className="network-inline-controls">
              <select
                aria-label="默认代理"
                value={currentDefault}
                disabled={saving || probingAll || !overview}
                onChange={(e) => void saveDefaultProxy(e.target.value ? e.target.value : null)}
              >
                <option value="">
                  自动（跟随系统{overview?.detected_system_proxy ? ` · ${shortProxyAddress(overview.detected_system_proxy)}` : ""}）
                </option>
                {!defaultHasOption && (
                  <option value={currentDefault}>{maskProxyUrl(currentDefault)}（当前配置）</option>
                )}
                {candidates.map((c) => (
                  <option key={c.value} value={c.value}>
                    {formatProxyOptionLabel(c, perspective)}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className="ghost small"
                disabled={saving}
                onClick={() => setAdding((v) => !v)}
              >
                {adding ? "收起" : "添加代理"}
              </button>
            </div>
          </div>

          <div className="setting-line">
            <SettingLabel
              label="当前真实出口"
              hint={overview?.default_exit?.asn ? `ASN ${overview.default_exit.asn}` : "点击右上角「全部测 IP」刷新"}
            />
            <span className={`network-exit-pill ${defaultExitBadge.tone}`}>
              {defaultExitBadge.routeLabel ? `${defaultExitBadge.routeLabel} · ` : ""}
              {defaultExitBadge.text}
            </span>
          </div>

          {adding && (
            <div className="setting-line network-add-line">
              <input
                value={customUrl}
                onChange={(e) => setCustomUrl(e.target.value)}
                placeholder="代理地址，如 http://127.0.0.1:7890 或 user:pass@host:18080"
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !isImeEvent(e)) {
                    e.preventDefault();
                    void addCustomProxy(false);
                  }
                }}
              />
              <input
                value={customLabel}
                onChange={(e) => setCustomLabel(e.target.value)}
                placeholder="备注（可选，如 美区节点）"
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !isImeEvent(e)) {
                    e.preventDefault();
                    void addCustomProxy(false);
                  }
                }}
              />
              <div className="network-add-actions">
                <button
                  type="button"
                  className="ghost small"
                  disabled={saving || !customUrl.trim()}
                  onClick={() => void addCustomProxy(false)}
                  title="仅保存到下方账号独立代理下拉列表，不改变默认代理"
                >
                  {saving ? "添加中…" : "仅添加到列表"}
                </button>
                <button
                  type="button"
                  className="primary small"
                  disabled={saving || !customUrl.trim()}
                  onClick={() => void addCustomProxy(true)}
                >
                  {saving ? "检测中…" : "保存并设为默认"}
                </button>
              </div>
            </div>
          )}

          {customProxies.map((c) => {
            const masked = maskProxyUrl(c.value);
            const title = c.label && c.label !== c.value ? c.label : masked;
            return (
              <div key={c.value} className="setting-line network-custom-proxy-line">
                <div className="network-custom-proxy-label" title={title}>
                  <span className="network-custom-proxy-text">{title}</span>
                  <InfoTip text={c.ip ? `实测出口 [${c.country ?? "?"}] ${c.ip}` : "尚未测通"} />
                </div>
                <button
                  type="button"
                  className="ghost small danger"
                  disabled={saving}
                  onClick={() => void removeCustomProxy(c.value)}
                >
                  移除
                </button>
              </div>
            );
          })}
        </div>
      </section>

      <section className="settings-section">
        <div className="settings-head">
          <h2 className="title-with-tip">
            防国内 IP 保护
            <InfoTip text="检测到账号真实出口为中国大陆 IP 时自动拦截启动，降低封号风险。" />
          </h2>
        </div>

        <div className="setting-card">
          {CN_GUARD_CANDIDATE_PROVIDERS.map((provider) => {
            const enabled = overview?.cn_guard_providers.includes(provider) ?? false;
            const label = providerDisplayName(provider);
            return (
              <div key={provider} className="setting-line">
                <div className="setting-label network-provider-label">
                  <VendorMark plugin={provider} size={16} />
                  <span>{label}</span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={enabled}
                  aria-label={`${enabled ? "关闭" : "开启"} ${label} 防国内 IP 保护`}
                  disabled={saving || !overview}
                  className={`toggle ${enabled ? "on" : ""}`}
                  onClick={() => void toggleCnGuard(provider)}
                >
                  <span />
                </button>
              </div>
            );
          })}
        </div>
      </section>

      <section className="settings-section">
        <div className="settings-head">
          <h2>账号独立代理</h2>
          {overview && accounts.length > 0 && <span className="chip">{accounts.length}</span>}
        </div>

        <div className="setting-card">
          {overview && accounts.length === 0 && (
            <div className="setting-line">
              <span className="setting-hint">
                暂无已添加的账号，请先在「设置 → AI 服务」中添加或登录账号。
              </span>
            </div>
          )}

          {accounts.map((acc) => {
            const badge = formatExitBadge(acc.exit);
            const displayLabel = formatAccountLabel(acc.label, acc.account_id, perspective);
            const quotaMatch = quota.data?.accounts.find((q) => q.account.id === acc.account_id);
            const email = acc.email ?? quotaMatch?.status.email ?? undefined;
            const plan = planLabel(acc.plan ?? quotaMatch?.status.plan ?? null);
            const loggedIn = acc.logged_in ?? quotaMatch?.status.logged_in;
            const identityMeta = [email, plan, acc.account_id].filter(Boolean).join(" · ");
            const busy = probingId === acc.account_id || probingAll;
            const currentValue = acc.proxy ?? "";
            const hasOption =
              !currentValue ||
              candidates.some((c) => c.value.toLowerCase() === currentValue.toLowerCase());
            return (
              <div key={acc.account_id} className="setting-line network-account-line">
                <div className="network-account-info">
                  <div className="setting-label network-account-title">
                    <VendorMark plugin={acc.provider} size={16} />
                    <span>{displayLabel}</span>
                    {loggedIn !== undefined && (
                      <span className={`chip small ${loggedIn ? "ok" : "warn"}`}>
                        {loggedIn ? "已登录" : "未登录"}
                      </span>
                    )}
                    {acc.cn_guard && (
                      <span className="chip small" title="已开启防国内 IP 直连保护">
                        防国内
                      </span>
                    )}
                  </div>
                  <div className="setting-hint network-account-sub">{identityMeta}</div>
                  <div className="network-account-exit">
                    <span className={`network-exit-pill ${badge.tone}`}>
                      {badge.routeLabel ? `${badge.routeLabel} · ` : ""}
                      {badge.text}
                    </span>
                    {acc.exit?.asn && <span className="muted small mono">{acc.exit.asn}</span>}
                  </div>
                </div>

                <div className="network-account-controls">
                  <select
                    aria-label={`${displayLabel} 代理`}
                    value={currentValue}
                    disabled={busy}
                    onChange={(e) =>
                      void saveAccountProxy(acc.account_id, e.target.value ? e.target.value : null)
                    }
                  >
                    <option value="">
                      跟随默认（{shortProxyAddress(overview?.default_proxy ?? overview?.detected_system_proxy)}）
                    </option>
                    {!hasOption && <option value={currentValue}>{maskProxyUrl(currentValue)}（当前配置）</option>}
                    {candidates.map((c) => (
                      <option key={c.value} value={c.value}>
                        {formatProxyOptionLabel(c, perspective)}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="ghost small network-probe-btn"
                    disabled={busy}
                    onClick={() => void probeOne(acc.account_id)}
                  >
                    {busy ? "实测中…" : "测 IP"}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </section>
    </>
  );
}
