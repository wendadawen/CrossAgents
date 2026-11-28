import { useCallback, useEffect, useState } from "react";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import { RefreshCw, ShieldCheck } from "lucide-react";
import { api, errorText } from "../api";
import { ErrorBox, SettingLabel, VendorMark } from "../components";
import { isImeEvent } from "../lib/ime";
import {
  CN_GUARD_CANDIDATE_PROVIDERS,
  formatExitBadge,
  formatProxyOptionLabel,
  providerDisplayName,
  shortProxyAddress,
} from "../lib/network";
import { formatAccountLabel } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";

export function NetworkPage() {
  const perspective = useHubPerspective();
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

  async function addCustomProxy() {
    const url = customUrl.trim();
    if (!url) return;
    setSaving(true);
    setError(undefined);
    try {
      await api.saveEgressProxy({
        url,
        label: customLabel.trim() || undefined,
      });
      const normalized = url.includes("://") ? url : `http://${url}`;
      const next = await api.updateNetwork({ default_proxy: normalized });
      setOverview(next);
      setOverview(await api.probeNetwork({}));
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

  return (
    <section className="settings-section network-page">
      <ErrorBox error={error} />

      <div className="setting-card">
        <div className="setting-line network-head-line">
          <SettingLabel
            label="默认出口与代理"
            hint="所有未单独指定的账号都按这里走；自动检测本地可用端口。"
          />
          <button
            type="button"
            className="ghost small"
            disabled={loading || probingAll}
            onClick={() => void probeAll()}
          >
            <span className="row" style={{ gap: 5 }}>
              <RefreshCw size={12} className={loading || probingAll ? "spin" : undefined} />
              <span>{probingAll ? "实测中…" : "重新实测 IP"}</span>
            </span>
          </button>
        </div>

        <div className="network-default-exit">
          <span className="muted small">当前默认真实出口</span>
          <span className={`network-exit-pill ${defaultExitBadge.tone}`}>
            {defaultExitBadge.routeLabel ? `${defaultExitBadge.routeLabel} · ` : ""}
            {defaultExitBadge.text}
          </span>
          {overview?.default_exit?.asn && (
            <span className="chip small mono">{overview.default_exit.asn}</span>
          )}
        </div>

        <div className="network-picker-row">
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
              <option value={currentDefault}>{currentDefault}（当前配置）</option>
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
            {adding ? "收起" : "+ 添加代理"}
          </button>
        </div>

        {adding && (
          <div className="network-add-form">
            <input
              value={customUrl}
              onChange={(e) => setCustomUrl(e.target.value)}
              placeholder="代理地址，如 http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
              onKeyDown={(e) => {
                if (e.key === "Enter" && !isImeEvent(e)) {
                  e.preventDefault();
                  void addCustomProxy();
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
                  void addCustomProxy();
                }
              }}
            />
            <button
              type="button"
              className="primary small"
              disabled={saving || !customUrl.trim()}
              onClick={() => void addCustomProxy()}
            >
              {saving ? "检测中…" : "保存并设为默认"}
            </button>
          </div>
        )}

        {customProxies.length > 0 && (
          <div className="network-custom-list">
            {customProxies.map((c) => (
              <div key={c.value} className="network-custom-item">
                <span className="mono small">{c.value}</span>
                <span className="muted small">{c.ip ? `[${c.country ?? "?"}] ${c.ip}` : "未测通"}</span>
                <button
                  type="button"
                  className="ghost small danger"
                  disabled={saving}
                  onClick={() => void removeCustomProxy(c.value)}
                >
                  移除
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="setting-card">
        <div className="setting-line">
          <SettingLabel
            label="防国内 IP 直连保护"
            hint="检测到账号真实出口为中国大陆 IP 时自动拦截启动，降低封号风险。"
          />
          <span className="chip small">
            <ShieldCheck size={12} /> 默认开启 Claude / Codex / Antigravity
          </span>
        </div>
        <div className="network-guard-grid">
          {CN_GUARD_CANDIDATE_PROVIDERS.map((provider) => {
            const enabled = overview?.cn_guard_providers.includes(provider) ?? false;
            return (
              <div key={provider} className="network-guard-item">
                <div className="row" style={{ gap: 8, minWidth: 0 }}>
                  <VendorMark plugin={provider} size={16} />
                  <span>{providerDisplayName(provider)}</span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={enabled}
                  disabled={saving || !overview}
                  className={`network-switch ${enabled ? "on" : ""}`}
                  onClick={() => void toggleCnGuard(provider)}
                >
                  {enabled ? "已开启保护" : "允许直连"}
                </button>
              </div>
            );
          })}
        </div>
      </div>

      <div className="setting-card">
        <div className="setting-line network-head-line">
          <SettingLabel
            label="多账号独立代理与出口 IP"
            hint="每个账号可单独指定代理，下面直接显示实测公网出口 IP。"
          />
          <button
            type="button"
            className="ghost small"
            disabled={probingAll || !overview?.accounts.length}
            onClick={() => void probeAll()}
          >
            {probingAll ? "实测中…" : "全部测 IP"}
          </button>
        </div>

        {overview && overview.accounts.length === 0 && (
          <p className="muted small" style={{ margin: "6px 0 0" }}>
            暂无已添加的账号，请先在「设置 → AI 服务」中添加或登录账号。
          </p>
        )}

        <div className="network-accounts-list">
          {(overview?.accounts ?? []).map((acc) => {
            const badge = formatExitBadge(acc.exit);
            const displayLabel = formatAccountLabel(acc.label, acc.account_id, perspective);
            const busy = probingId === acc.account_id || probingAll;
            const currentValue = acc.proxy ?? "";
            const hasOption =
              !currentValue ||
              candidates.some((c) => c.value.toLowerCase() === currentValue.toLowerCase());
            return (
              <div key={acc.account_id} className="network-account-row">
                <div className="network-account-meta">
                  <VendorMark plugin={acc.provider} size={17} />
                  <div className="network-account-names">
                    <div className="network-account-title">
                      <span>{displayLabel}</span>
                      {acc.cn_guard && (
                        <span className="chip small" title="已开启防国内 IP 直连保护">
                          防国内保护
                        </span>
                      )}
                    </div>
                    <span className="muted small mono">{acc.account_id}</span>
                  </div>
                </div>

                <div className="network-account-exit">
                  <span className={`network-exit-pill ${badge.tone}`}>
                    {badge.routeLabel ? `${badge.routeLabel} · ` : ""}
                    {badge.text}
                  </span>
                  {acc.exit?.asn && <span className="muted small mono">{acc.exit.asn}</span>}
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
                    {!hasOption && <option value={currentValue}>{currentValue}（当前配置）</option>}
                    {candidates.map((c) => (
                      <option key={c.value} value={c.value}>
                        {formatProxyOptionLabel(c, perspective)}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="ghost small"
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
      </div>
    </section>
  );
}
