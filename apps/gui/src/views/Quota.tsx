// 用量: each account's subscription quota; account management for 设置 → AI 服务.

import { useEffect, useRef, useState, type FormEvent } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { ImportableAccount } from "@bindings/ImportableAccount";
import type { LoginStarted } from "@bindings/LoginStarted";
import type { RateWindow } from "@bindings/RateWindow";
import type { ResetCredit } from "@bindings/ResetCredit";
import { api, errorText } from "../api";
import { ErrorBox, Field, VendorMark, vendorName } from "../components";
import { prefetchQuota, useQuota } from "../lib/quotaStore";
import { creditText, level, planLabel, resetText, windowLabel, type Level } from "../lib/quota";
import {
  copyLoginOptionLabel,
  formatAccountLabel,
  hubSubject,
  localLoginOptionLabel,
  missingLoginHint,
  scanLoginHint,
  sharedKeychainHint,
  type HubPerspective,
} from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { useArmed } from "../parts";
import { withoutAddresses } from "./services/redact";

export { prefetchQuota, useQuota };

type AccountHealth = Level | "unknown";

function accountHealth({ status, at_risk, egress_block }: AccountQuota): AccountHealth {
  if (!status.logged_in || at_risk || egress_block || status.limit_reached) return "danger";
  const windows = [...status.rate_limits, ...status.limits.slice(1).flatMap((g) => g.windows)];
  return windows.length ? level(Math.max(...windows.map((w) => w.used_percent))) : "unknown";
}

/** 用量: one card per account — what is left in each limit window and when it resets. */
export function QuotaSection() {
  const quota = useQuota();
  const perspective = useHubPerspective();
  const accounts = quota.data?.accounts ?? [];

  return (
    <section className="quota-section">
      <ErrorBox error={quota.error} />
      {quota.data && !accounts.length && (
        <p className="muted quota-empty">
          还没有账号。<a href="#/settings/services">去「设置 → AI 服务」添加</a>
        </p>
      )}
      {accounts.length > 0 && (
        <div className="accounts accounts-deck">
          {accounts.map((a, i) => (
            <AccountRow key={a.account.id} quota={a} perspective={perspective} color={seriesColor(i)} />
          ))}
        </div>
      )}
    </section>
  );
}

/**
 * Per-vendor account management (add, edit identity/id, per-account self-check, login, remove),
 * hosted inside 设置 → AI 服务. Quota meters live strictly in QuotaSection (用量).
 */
export function VendorAccountsSection({ provider }: { provider: string }) {
  const quota = useQuota();
  const perspective = useHubPerspective();
  const [adding, setAdding] = useState(false);
  const [dismissedError, setDismissedError] = useState<string>();
  useEffect(() => {
    setAdding(false);
    setDismissedError(undefined);
  }, [provider]);

  const allAccounts = quota.data?.accounts ?? [];
  const accounts = allAccounts.filter((a) => a.account.provider === provider);
  const visibleError = quota.error && quota.error !== dismissedError ? quota.error : undefined;

  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>账号</h2>
        {accounts.length > 0 && <span className="chip">{accounts.length}</span>}
        <div className="spacer" />
        {!adding && (
          <button type="button" className="primary small" onClick={() => setAdding(true)}>
            添加账号
          </button>
        )}
      </div>
      {visibleError && (
        <div className="error error-banner-row" role="alert">
          <span className="error-banner-text">{visibleError}</span>
          <div className="error-banner-actions">
            <button type="button" className="ghost small" onClick={() => quota.reload()}>
              重试
            </button>
            <button type="button" className="ghost small" onClick={() => setDismissedError(visibleError)}>
              关闭
            </button>
          </div>
        </div>
      )}
      {adding && (
        <AddAccount
          fixedProvider={provider}
          providers={quota.data?.providers ?? [provider]}
          existingIds={allAccounts.map((a) => a.account.id)}
          perspective={perspective}
          onDone={() => (setAdding(false), quota.reload())}
        />
      )}
      {accounts.length > 0 && (
        <div className="service-account-list">
          {accounts.map((a) => (
            <ServiceAccountCard
              key={a.account.id}
              quota={a}
              perspective={perspective}
              onChange={quota.reload}
            />
          ))}
        </div>
      )}
      {quota.data && !accounts.length && !adding && (
        <p className="setting-hint">暂无 {vendorName(provider)} 账号，点击右上角「添加账号」开始登录。</p>
      )}
    </section>
  );
}

function selfCheckBadge(status?: string | null) {
  switch (status) {
    case "ok":
      return { cls: "ok", label: "自检通过" };
    case "auth_required":
      return { cls: "warn", label: "未登录" };
    case "quota_error":
      return { cls: "warn", label: "额度不足" };
    case "network_error":
      return { cls: "warn", label: "网络受阻" };
    case "protocol_failed":
      return { cls: "danger", label: "协议异常" };
    default:
      return { cls: "danger", label: "自检失败" };
  }
}

/**
 * Focused account management card inside 设置 → AI 服务: identity, display name/ID editing,
 * per-account self-check, login, and removal — free of quota bars or TokenUsage charts.
 */
function ServiceAccountCard({
  quota,
  perspective,
  onChange,
}: {
  quota: AccountQuota;
  perspective: HubPerspective;
  onChange: () => void;
}) {
  const { account, status, at_risk: atRisk, egress_block: blocked, self_check: selfCheck } = quota;
  const [login, setLogin] = useState<LoginStarted>();
  const [checking, setChecking] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editLabel, setEditLabel] = useState(account.label);
  const [editId, setEditId] = useState(account.id);
  const [savingEdit, setSavingEdit] = useState(false);
  const [editError, setEditError] = useState<string>();
  const [error, setError] = useState<string>();
  const remove = useArmed();
  const rearm = useArmed();
  const [rearming, setRearming] = useState(false);

  const displayName = formatAccountLabel(account.label, account.id, perspective);
  const plan = planLabel(status.plan);
  const isChecking = checking || Boolean(selfCheck?.checking);
  // A read that could not tell (the CLI did not answer, could not run) is not a logout.
  const unknown = !status.logged_in && Boolean(status.login_unknown);
  const statusTone = atRisk ? "danger" : blocked || unknown ? "warn" : status.logged_in ? "ok" : "danger";
  const statusText = atRisk
    ? "风控暂停"
    : blocked
      ? "出口待确认"
      : status.logged_in
        ? "已登录"
        : unknown
          ? "状态未知"
          : "未登录";

  const wasLoggedIn = useRef(status.logged_in);
  useEffect(() => {
    if (status.logged_in && !wasLoggedIn.current) setLogin(undefined);
    wasLoggedIn.current = status.logged_in;
  }, [status.logged_in]);

  useEffect(() => {
    if (!selfCheck?.checking) return;
    let left = 45;
    const timer = setInterval(() => {
      onChange();
      if (--left <= 0) clearInterval(timer);
    }, 2000);
    return () => clearInterval(timer);
  }, [selfCheck?.checking, onChange]);

  function openEdit() {
    setEditLabel(account.label);
    setEditId(account.id);
    setEditError(undefined);
    setEditing(true);
  }

  async function saveEdit(e: FormEvent) {
    e.preventDefault();
    const nextLabel = editLabel.trim();
    const nextId = editId.trim();
    if (!nextLabel || !nextId) {
      setEditError("显示名和账号 ID 都不能为空。");
      return;
    }
    setSavingEdit(true);
    setEditError(undefined);
    try {
      await api.updateAccount(account.id, {
        id: nextId !== account.id ? nextId : undefined,
        label: nextLabel !== account.label ? nextLabel : undefined,
      });
      setEditing(false);
      onChange();
    } catch (err) {
      setEditError(errorText(err));
    } finally {
      setSavingEdit(false);
    }
  }

  async function runSelfCheck() {
    setChecking(true);
    setError(undefined);
    try {
      await api.selfCheckAccount(account.id);
      onChange();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setChecking(false);
    }
  }

  async function rearmAccount() {
    setRearming(true);
    setError(undefined);
    try {
      await api.rearmAccount(account.id);
      onChange();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setRearming(false);
    }
  }

  async function startLogin() {
    setError(undefined);
    try {
      setLogin(await api.login(account.id));
    } catch (err) {
      setError(errorText(err));
    }
  }

  const checkBadge = selfCheck?.status ? selfCheckBadge(selfCheck.status) : undefined;
  const checkSeconds =
    selfCheck?.latency_ms != null ? `${(selfCheck.latency_ms / 1000).toFixed(1)}s` : undefined;
  const checkDetail = [selfCheck?.message, checkSeconds].filter(Boolean).join(" · ");

  return (
    <article className={`service-account-card${atRisk ? " is-risk" : blocked ? " is-blocked" : ""}`}>
      <div className="service-account-head">
        <span className={`service-account-dot ${statusTone}`} aria-hidden="true" />
        <div className="service-account-identity">
          <div className="service-account-title">
            <strong className="service-account-name">{displayName}</strong>
            {status.email && <span className="service-account-email">{status.email}</span>}
          </div>
          <div className="service-account-meta">
            <span>ID: <code className="mono">{account.id}</code></span>
            {quota.models.length > 0 && <span>· {quota.models.length} 个模型</span>}
            {quota.agents.length > 0 && <span>· {quota.agents.length} 个关联会话</span>}
          </div>
          {status.note && <div className="setting-hint">{withoutAddresses(status.note)}</div>}
        </div>
        <div className="service-account-badges">
          {account.codebuddy_site && (
            <span className="chip small">{account.codebuddy_site === "china" ? "国内站" : "国际站"}</span>
          )}
          {plan && <span className="chip small">{plan}</span>}
          <span className={`chip small ${statusTone}`}>{statusText}</span>
        </div>
      </div>

      {atRisk && (
        <div className="account-alert danger">
          <span className="account-alert-title"><span aria-hidden="true">✕</span> 风控暂停</span>
          <span className="account-alert-text">{atRisk}</span>
          <span className="account-alert-hint">
            为避免触发风控不会自动重试。先在厂商那边完成验证；处理好了，或者确认是误判，点「重新启用」。
          </span>
          <span className="account-alert-actions">
            <button
              type="button"
              className={`ghost small ${rearm.armed ? "armed" : ""}`}
              disabled={rearming}
              onClick={() => rearm.click(() => void rearmAccount())}
              title="清掉这次暂停和已记的风控信号，下次按需重新读取账号状态"
            >
              {rearming ? "启用中…" : rearm.armed ? "再点一次确认启用" : "重新启用"}
            </button>
          </span>
        </div>
      )}
      {blocked && (
        <div className="account-alert warn">
          <span className="account-alert-title"><span aria-hidden="true">!</span> 出口变了 · 等你确认</span>
          <span className="account-alert-text">{blocked}</span>
        </div>
      )}

      {editing && (
        <form className="service-account-edit" onSubmit={(e) => void saveEdit(e)}>
          <div className="service-account-edit-fields">
            <Field label="显示名">
              <input
                value={editLabel}
                onChange={(e) => setEditLabel(e.target.value)}
                required
                placeholder="工作账号"
              />
            </Field>
            <Field label="账号 ID（小写字母/数字/连字符）" hint="修改 ID 会同步更新关联会话；运行中的会话需先停止。">
              <input
                value={editId}
                onChange={(e) => setEditId(e.target.value)}
                required
                placeholder="provider-name"
              />
            </Field>
          </div>
          <ErrorBox error={editError} />
          <div className="service-account-edit-actions">
            <button type="submit" className="primary small" disabled={savingEdit}>
              {savingEdit ? "保存中…" : "保存"}
            </button>
            <button
              type="button"
              className="ghost small"
              disabled={savingEdit}
              onClick={() => setEditing(false)}
            >
              取消
            </button>
          </div>
        </form>
      )}

      {login && (
        <div className="notice">
          {login.manual ? (
            <>
              这个账号要在终端里登录：
              {login.manual.map((step, i) => (
                <span key={step}>
                  {i === 0 ? "运行 " : "，再输入 "}
                  <code>{step}</code>
                </span>
              ))}
              。登录好后这里会在一分钟内变成已登录。
            </>
          ) : login.url ? (
            <>
              在浏览器里完成登录：
              <a href={login.url} target="_blank" rel="noreferrer">
                打开登录页
              </a>
              ，登录好后这里会自动变成已登录。
            </>
          ) : (
            <span title={login.command}>已在你的浏览器里打开授权页，完成授权后这里会自动变成已登录。</span>
          )}
        </div>
      )}

      {(isChecking || checkBadge) && (
        <div
          className="service-account-check setting-hint"
          title={selfCheck?.checked_at ? `最近自检：${new Date(selfCheck.checked_at).toLocaleString()}` : undefined}
        >
          {isChecking ? (
            <span>正在对该账号发起自检（验证登录、代理与模型响应）…</span>
          ) : (
            checkBadge && (
              <>
                <span className={`chip small ${checkBadge.cls}`}>{checkBadge.label}</span>
                {checkDetail && <span className="cli-check-text">{checkDetail}</span>}
              </>
            )
          )}
        </div>
      )}

      <ErrorBox error={error} />

      <div className="service-account-actions">
        <button
          type="button"
          className="ghost small"
          disabled={!!atRisk || isChecking}
          onClick={() => void runSelfCheck()}
          title="用该账号真实发起一条短对话，验证登录、代理与可用性"
        >
          {isChecking ? "自检中…" : "自检"}
        </button>
        {!editing && (
          <button type="button" className="ghost small" onClick={openEdit}>
            编辑
          </button>
        )}
        <button
          type="button"
          className="ghost small"
          onClick={() => void startLogin()}
          disabled={!!atRisk}
          title={atRisk ? "账号因风控暂停，请先完成厂商验证" : undefined}
        >
          {status.logged_in ? "重新登录" : "登录"}
        </button>
        <button
          type="button"
          className={`ghost small danger ${remove.armed ? "armed" : ""}`}
          onClick={() =>
            remove.click(() =>
              api.deleteAccount(account.id).then(onChange, (err) => setError(errorText(err))),
            )
          }
          title="从 CrossAgents 移除账号，保留账号目录里的文件"
        >
          {remove.armed ? "再点一次移除" : "移除"}
        </button>
      </div>
    </article>
  );
}

/** Account i's colour in every chart: categorical slot i, in list order. */
const seriesColor = (i: number) => `var(--series-${(i % 8) + 1})`;


function QuotaMeter({ window: w, reached, group }: { window: RateWindow; reached: boolean; group?: string }) {
  const tone = level(w.used_percent, reached && w.used_percent >= 100);
  const used = Math.max(0, Math.min(100, Math.round(w.used_percent)));
  const value = 100 - used;
  const label = windowLabel(w).replace(/限额$/, "") || windowLabel(w);
  const name = group && group !== label ? `${group} · ${label}` : label;
  const reset = resetText(w.resets_at);
  const pool = w.total != null && w.remaining != null ? `${creditNumber(w.remaining)} / ${creditNumber(w.total)}` : undefined;
  const amount = `剩余 ${pool ?? `${value}%`}`;

  return (
    <div className="account-meter">
      <div className="account-meter-heading">
        <span className="account-meter-name">{name}</span>
        <span className={`account-meter-value ${tone}`}>{amount}</span>
      </div>
      <div className={`quota-bar account-meter-bar ${tone}`} role="progressbar" aria-label={name} aria-valuenow={value} aria-valuetext={amount}>
        <span style={{ width: `${value}%` }} />
      </div>
      {reset && <span className="account-meter-reset" title={w.resets_at ?? undefined}>{reset}</span>}
    </div>
  );
}

/** One account on 用量: identity and plan, a bar per limit window, extra credits, reset credits, one-line alerts. */
function AccountRow({ quota, perspective, color }: { quota: AccountQuota; perspective: HubPerspective; color: string }) {
  const { account, status, at_risk: atRisk, egress_block: blocked } = quota;
  const name = formatAccountLabel(account.label, account.id, perspective);
  const plan = planLabel(status.plan);
  const credits = status.credits;
  const balance = credits && (credits.has_credits || credits.unlimited)
    ? credits.unlimited ? "不限" : creditText(credits.balance) ?? "—"
    : null;
  const windows = status.rate_limits;
  const extraGroups = status.limits.slice(1).filter((g) => g.windows.length > 0);
  const hasWindows = windows.length > 0 || extraGroups.length > 0;
  const health = accountHealth(quota);
  const stateLabel = atRisk ? "风控暂停" : blocked ? "出口待确认"
    : !status.logged_in ? (status.login_unknown ? "状态未知" : "未登录")
    : status.limit_reached ? "已达限额" : health === "danger" ? "快用完" : health === "warn" ? "偏紧" : undefined;

  return (
    <article className={`account-row ${atRisk ? "is-risk" : blocked ? "is-blocked" : ""}`}>
      <div className="account-summary">
        <header className="account-heading">
          <span className="account-vendor" style={{ borderColor: color }}>
            <VendorMark plugin={account.provider} size={19} />
          </span>
          <div className="account-identity">
            <h3 className="account-name" title={name}>{name}</h3>
            <p className="account-meta">
              {vendorName(account.provider)}
              {account.codebuddy_site && ` · ${account.codebuddy_site === "china" ? "国内站" : "国际站"}`}
              {plan && ` · ${plan}`}
            </p>
          </div>
          {stateLabel && <span className={`health ${blocked && !atRisk ? "warn" : health}`}>{stateLabel}</span>}
        </header>

        {atRisk && (
          <p className="account-alert-line danger" title={atRisk}>
            风控暂停：先在厂商那边完成验证，再到「设置 → AI 服务」点「重新启用」。
          </p>
        )}
        {blocked && !atRisk && (
          <p className="account-alert-line warn" title={blocked}>
            出口变了：在通知里选「允许」后，才会用这个出口启动会话。
          </p>
        )}

        {status.logged_in && hasWindows && (
          <div className="account-meters">
            {windows.map((w) => <QuotaMeter key={w.name} window={w} reached={status.limit_reached} />)}
            {extraGroups.map((g) => g.windows.map((w) => (
              <QuotaMeter key={`${g.id}-${w.name}`} window={w} reached={g.reached} group={g.name ?? g.model ?? g.id} />
            )))}
          </div>
        )}
        {status.logged_in && !hasWindows && (
          <div className="account-missing">
            <span>{status.note ? "额度暂不可用" : "暂无额度数据"}</span>
          </div>
        )}
        {status.logged_in && balance != null && (
          <div className="account-balance" title="限额用完后从额外额度扣费">
            <span>额外额度</span><strong>{balance}</strong>
          </div>
        )}
        {status.logged_in && <ResetCredits credits={status.reset_credits} />}
      </div>
    </article>
  );
}

/** "额度重置券 · 3 张可用 · 最早 11月21日 过期", the titles on hover. */
function ResetCredits({ credits }: { credits: ResetCredit[] }) {
  const available = credits.filter((c) => c.status === "available");
  if (!available.length) return null;
  const soonest = available
    .map((c) => c.expires_at)
    .filter((d): d is string => !!d)
    .sort()[0];
  const date = soonest ? new Date(soonest) : undefined;
  return (
    <div className="account-balance" title={available.map((c) => `${c.title}${c.description ? ` — ${c.description}` : ""}`).join("\n")}>
      <div>
        额度重置券
        <div className="quota-sub">用一张可以把限额清零，在 Codex 里使用</div>
      </div>
      <strong>
        {available.length} 张可用{date ? ` · 最早 ${date.getMonth() + 1}月${date.getDate()}日过期` : ""}
      </strong>
    </div>
  );
}


/** "466", "1,234.5": credits as people read them. */
const creditNumber = (x: number) => x.toLocaleString(undefined, { maximumFractionDigits: 2 });

function suggestAccountId(provider: string, label: string, existingIds: readonly string[]): string {
  const existing = new Set(existingIds);
  const asciiSlug = label
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  const prov = provider
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "");
  let base = prov || "account";
  if (asciiSlug && asciiSlug !== prov) {
    base = asciiSlug.startsWith(`${prov}-`) ? asciiSlug : `${base}-${asciiSlug}`;
  } else if (existing.has(base)) {
    base = `${base}-work`;
  }
  if (!existing.has(base)) return base;
  for (let i = 2; i < 100; i++) {
    const candidate = `${base}-${i}`;
    if (!existing.has(candidate)) return candidate;
  }
  return `${base}-${Date.now()}`;
}

function AddAccount({
  fixedProvider,
  providers,
  existingIds = [],
  perspective,
  onDone,
}: {
  fixedProvider?: string;
  providers: string[];
  existingIds?: string[];
  perspective: HubPerspective;
  onDone: () => void;
}) {
  const isRemote = perspective.remote;
  const [provider, setProvider] = useState("");
  const chosenInitial = fixedProvider || providers[0] || "";
  const [label, setLabel] = useState("");
  const [id, setId] = useState(() => suggestAccountId(chosenInitial, "", existingIds));
  const [idTouched, setIdTouched] = useState(false);
  const [selectedSource, setSource] = useState<"local" | "new" | "copy">("new");
  const [site, setSite] = useState<"china" | "international">("china");
  const [candidates, setCandidates] = useState<ImportableAccount[]>();
  const [confirmed, setConfirmed] = useState(false);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const chosen = fixedProvider || provider || providers[0] || "";
  const sharedLogin = chosen === "antigravity";
  const source = sharedLogin ? "local" : selectedSource;
  const candidate = candidates?.find((c) => c.provider === chosen);

  // Keep auto-suggested slug in sync with provider & display label until edited by hand.
  const existingKey = existingIds.join(",");
  useEffect(() => {
    if (!idTouched && chosen) {
      setId(suggestAccountId(chosen, label, existingKey ? existingKey.split(",") : []));
    }
  }, [chosen, label, idTouched, existingKey]);

  // The logins this machine has are only needed once copying is picked.
  useEffect(() => {
    if (source !== "copy" || candidates) return;
    let live = true;
    api.importCandidates().then(
      (found) => live && setCandidates(found.candidates),
      (err) => live && setError(errorText(err)),
    );
    return () => {
      live = false;
    };
  }, [source, candidates]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      // A copy gets its own home; the original login file is left as it is.
      if (source === "copy") {
        await api.importAccount({ provider: chosen, id: id.trim(), label: label.trim() || null, confirm: confirmed });
        onDone();
        return;
      }
      const account = await api.createAccount({
        codebuddy_site: chosen === "codebuddy" && source === "new" ? site : null,
        id: id.trim(),
        provider: chosen,
        label: label.trim() || null,
        home: null,
        import_default: source === "local",
      });
      if (chosen === "codebuddy" && source === "new" && account.codebuddy_site !== site) {
        await api.deleteAccount(account.id);
        throw new Error("当前 hub 不支持独立站点登录；请同时更新 hub 和 GUI。此次未启动登录，刚登记的账号已撤回。");
      }
      // A fresh login home starts logged out: open the login right away.
      if (source === "new") {
        const started = await api.login(account.id);
        if (started.url) window.open(started.url, "_blank");
      }
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="card form" onSubmit={submit}>
      {isRemote && (
        <div className="notice">
          当前处于远程模式，这里管理的是 {hubSubject(perspective)} 上的账号（需管理权限）。
        </div>
      )}
      <div className="row" style={{ alignItems: "flex-start" }}>
        {!fixedProvider && (
          <Field label="服务">
            <select
              value={chosen}
              onChange={(e) => {
                setProvider(e.target.value);
                setConfirmed(false);
              }}
            >
              {providers.map((p) => (
                <option key={p}>{p}</option>
              ))}
            </select>
          </Field>
        )}
        <Field label="显示名">
          <input value={label} onChange={(e) => setLabel(e.target.value)} placeholder="工作账号 / 公司企业号" />
        </Field>
        <Field label="账号 ID（自动生成，可修改）" hint="仅支持小写字母、数字和连字符（添加后仍可编辑修改）。">
          <input
            value={id}
            onChange={(e) => {
              setIdTouched(true);
              setId(e.target.value);
            }}
            required
            placeholder={`${chosen}-${source === "copy" ? "import" : "work"}`}
          />
        </Field>
      </div>
      <div className="choice">
        {!sharedLogin && <label>
          <input type="radio" checked={source === "new"} onChange={() => setSource("new")} /> 新的独立登录（会打开浏览器登录）
        </label>}
        <label>
          <input type="radio" checked={source === "local"} onChange={() => setSource("local")} /> {localLoginOptionLabel(perspective)}
        </label>
        {!sharedLogin && <label>
          <input type="radio" checked={source === "copy"} onChange={() => setSource("copy")} /> {copyLoginOptionLabel(perspective)}
        </label>}
      </div>
      {sharedLogin && <p className="muted small">{sharedKeychainHint(perspective)}</p>}
      {source === "copy" && (
        <div className="choice">
          {!candidates ? (
            <p className="muted small">{scanLoginHint(perspective)}</p>
          ) : !candidate ? (
            <p className="muted small">
              {missingLoginHint(chosen, perspective)}
            </p>
          ) : (
            <>
              <p className="small">
                找到 <code>{candidate.source}</code>，将复制到 CrossAgents 的账号目录。
              </p>
              <div className="notice">{candidate.warning}</div>
              <label className="check">
                <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} /> 我知道了，仍然导入
              </label>
            </>
          )}
        </div>
      )}
      {chosen === "codebuddy" && source === "new" && (
        <Field label="CodeBuddy 站点" hint="国内站与国际站请分别添加账号。">
          <select value={site} onChange={(e) => setSite(e.target.value as "china" | "international")}>
            <option value="china">国内站</option>
            <option value="international">国际站</option>
          </select>
        </Field>
      )}
      <ErrorBox error={error} />
      <div className="row">
        <button type="submit" className="primary" disabled={busy || !id.trim() || !chosen || (source === "copy" && (!candidate || !confirmed))}>
          添加
        </button>
        <button type="button" className="ghost" onClick={onDone}>
          取消
        </button>
      </div>
    </form>
  );
}
