import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { api, errorText } from "../api";
import type { EgressCandidate } from "@bindings/EgressCandidate";
import { ErrorBox, InfoTip, VendorMark } from "../components";
import { seedNetworkOverview, useSharedNetwork } from "../hub";
import { isImeEvent } from "../lib/ime";
import {
  CN_GUARD_CANDIDATE_PROVIDERS,
  formatExitBadge,
  isChinaCountry,
  providerDisplayName,
  proxyName,
  proxyValueName,
} from "../lib/network";
import type { HubPerspective } from "../lib/perspective";
import { planLabel } from "../lib/quota";
import { formatAccountLabel } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { useQuota } from "../lib/quotaStore";
import { ProxyPicker, type ProxyChoice } from "../ui/ProxyPicker";
import type { ExitProbeInfo } from "@bindings/ExitProbeInfo";

/** One picker line per candidate: region, a name with no address in it, latency. */
function proxyChoices(
  follow: ProxyChoice,
  current: string,
  candidates: readonly EgressCandidate[],
  perspective: HubPerspective,
): ProxyChoice[] {
  const known = !current || candidates.some((c) => c.value.toLowerCase() === current.toLowerCase());
  return [
    follow,
    ...(known ? [] : [{ value: current, name: proxyValueName(current) }]),
    ...candidates.map((c) => ({
      value: c.value,
      name: proxyName(c, perspective),
      region: c.country?.toUpperCase(),
      latencyMs: c.latency_ms ?? undefined,
      dead: !c.ip,
      cn: isChinaCountry(c.country),
    })),
  ];
}

/** The measured exit as one line: 经代理 · HK · 85ms. */
function ExitPill({ exit }: { exit?: ExitProbeInfo | null }) {
  const badge = formatExitBadge(exit);
  return (
    <span className={`network-exit-pill ${badge.tone}`}>
      {badge.routeLabel ? `${badge.routeLabel} · ` : ""}
      {badge.text}
    </span>
  );
}

export function NetworkPage() {
  const perspective = useHubPerspective();
  const quota = useQuota();
  const network = useSharedNetwork();
  const overview = network.data;
  const loading = network.loading && !overview;
  const [probingAll, setProbingAll] = useState(false);
  const [probingId, setProbingId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const [adding, setAdding] = useState(false);
  const [customUrl, setCustomUrl] = useState("");
  const [customLabel, setCustomLabel] = useState("");
  const error = actionError ?? network.error;

  async function saveDefaultProxy(next: string | null) {
    setSaving(true);
    setActionError(undefined);
    try {
      const updated = await api.updateNetwork({ default_proxy: next });
      seedNetworkOverview(updated);
      const probed = await api.probeNetwork({});
      seedNetworkOverview(probed);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function toggleCnGuard(provider: string) {
    if (!overview) return;
    setSaving(true);
    setActionError(undefined);
    const active = new Set(overview.cn_guard_providers);
    if (active.has(provider)) {
      active.delete(provider);
    } else {
      active.add(provider);
    }
    try {
      seedNetworkOverview(await api.updateNetwork({ cn_guard_providers: [...active] }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function saveAccountProxy(accountId: string, next: string | null) {
    setProbingId(accountId);
    setActionError(undefined);
    try {
      await api.setAccountEgress(accountId, { proxy: next });
      seedNetworkOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function probeAll() {
    setProbingAll(true);
    setActionError(undefined);
    try {
      seedNetworkOverview(await api.probeNetwork({}));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingAll(false);
    }
  }

  async function probeOne(accountId: string) {
    setProbingId(accountId);
    setActionError(undefined);
    try {
      seedNetworkOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function addCustomProxy(setAsDefault: boolean) {
    const url = customUrl.trim();
    if (!url) return;
    setSaving(true);
    setActionError(undefined);
    try {
      await api.saveEgressProxy({
        url,
        label: customLabel.trim() || undefined,
      });
      if (setAsDefault) {
        const normalized = url.includes("://") ? url : `http://${url}`;
        const next = await api.updateNetwork({ default_proxy: normalized });
        seedNetworkOverview(next);
        seedNetworkOverview(await api.probeNetwork({}));
      } else {
        seedNetworkOverview(await api.network());
      }
      setCustomUrl("");
      setCustomLabel("");
      setAdding(false);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function removeCustomProxy(url: string) {
    setSaving(true);
    setActionError(undefined);
    try {
      await api.saveEgressProxy({ url, remove: true });
      if (overview?.default_proxy?.toLowerCase() === url.toLowerCase()) {
        seedNetworkOverview(await api.updateNetwork({ default_proxy: null }));
      } else {
        seedNetworkOverview(await api.network());
      }
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  const candidates = overview?.candidates ?? [];
  const customProxies = candidates.filter((c) => c.source === "custom");
  const currentDefault = overview?.default_proxy ?? "";
  const accounts = overview?.accounts ?? [];
  const defaultChoices = proxyChoices({ value: "", name: "自动（跟随系统）" }, currentDefault, candidates, perspective);
  const followDefault: ProxyChoice = {
    value: "",
    name: "跟随默认",
    region: overview?.default_exit?.country?.toUpperCase(),
    latencyMs: overview?.default_exit?.latency_ms ?? undefined,
    cn: isChinaCountry(overview?.default_exit?.country),
  };

  return (
    <>
      <ErrorBox error={error} />

      <section className="settings-section">
        <div className="settings-head">
          <h2>默认代理</h2>
          <div className="spacer" />
          <button type="button" className="ghost small" disabled={saving} onClick={() => setAdding((v) => !v)}>
            {adding ? "收起" : "添加代理"}
          </button>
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
          <div className="setting-line net-line">
            <span className="setting-label net-line-label">默认出口</span>
            <ProxyPicker
              label="默认出口"
              value={currentDefault}
              choices={defaultChoices}
              disabled={saving || probingAll || !overview}
              onChange={(next) => void saveDefaultProxy(next || null)}
            />
          </div>

          <div className="setting-line net-line">
            <span className="setting-label net-line-label">实际出口</span>
            <ExitPill exit={overview?.default_exit} />
          </div>

          {adding && (
            <div className="setting-line network-add-line">
              <input
                value={customUrl}
                onChange={(e) => setCustomUrl(e.target.value)}
                placeholder="代理地址，如 http://127.0.0.1:7890"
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
                placeholder="名称（可选，如 美区节点）"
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

          {customProxies.map((c) => (
            <div key={c.value} className="setting-line network-custom-proxy-line">
              <span className={`net-region${isChinaCountry(c.country) ? " cn" : ""}${c.country ? "" : " none"}`}>
                {c.country?.toUpperCase() ?? "—"}
              </span>
              <span className="network-custom-proxy-text">{proxyName(c, perspective)}</span>
              <span className={`net-choice-ms${c.ip ? "" : " bad"}`}>
                {c.ip ? (c.latency_ms != null ? `${c.latency_ms}ms` : "") : "不通"}
              </span>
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
              <div key={provider} className="setting-line net-line">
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
              <span className="setting-hint net-one" title="先在「AI 服务」里添加账号">还没有账号</span>
            </div>
          )}

          {accounts.map((acc) => {
            const displayLabel = formatAccountLabel(acc.label, acc.account_id, perspective);
            const quotaMatch = quota.data?.accounts.find((q) => q.account.id === acc.account_id);
            const email = acc.email ?? quotaMatch?.status.email ?? undefined;
            const plan = planLabel(acc.plan ?? quotaMatch?.status.plan ?? null);
            const loggedIn = acc.logged_in ?? quotaMatch?.status.logged_in;
            const identityMeta = [email, plan].filter(Boolean).join(" · ");
            const busy = probingId === acc.account_id || probingAll;
            const currentValue = acc.proxy ?? "";
            return (
              <div key={acc.account_id} className="setting-line network-account-line">
                <div className="net-acc-head">
                  <VendorMark plugin={acc.provider} size={16} />
                  <span className="net-acc-name">{displayLabel}</span>
                  {loggedIn !== undefined && (
                    <span
                      className={`net-dot ${loggedIn ? "ok" : "warn"}`}
                      role="img"
                      aria-label={loggedIn ? "已登录" : "未登录"}
                    />
                  )}
                  <ExitPill exit={acc.exit} />
                </div>
                {identityMeta && <div className="net-acc-meta">{identityMeta}</div>}
                <div className="network-account-controls">
                  <ProxyPicker
                    label={`${displayLabel} 的出口`}
                    value={currentValue}
                    choices={proxyChoices(followDefault, currentValue, candidates, perspective)}
                    disabled={busy}
                    onChange={(next) => void saveAccountProxy(acc.account_id, next || null)}
                  />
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
