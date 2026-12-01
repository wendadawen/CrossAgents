// 用量: each account's subscription quota; account management for 设置 → AI 服务.

import { useEffect, useRef, useState, type FormEvent } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { LoginStarted } from "@bindings/LoginStarted";
import type { RateWindow } from "@bindings/RateWindow";
import type { ResetCredit } from "@bindings/ResetCredit";
import { api, errorText } from "../api";
import { checkIsRecent, lastCheckTip } from "../ui/selfCheck";
import { ErrorBox, Field, VendorMark, vendorName } from "../components";
import { usePlugins, useSharedNodes } from "../hub";
import { parseModelList, RELAY_VENDORS, relayHint } from "../lib/accounts";
import { prefetchQuota, useQuota } from "../lib/quotaStore";
import { creditText, level, planLabel, resetText, windowLabel, type Level } from "../lib/quota";
import { formatAccountLabel, hubSubject, type HubPerspective } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { useArmed } from "../parts";
import { withoutAddresses } from "./services/redact";
import { MoreMenu, type MoreItem } from "../ui/MoreMenu";

export { prefetchQuota, useQuota };

type AccountHealth = Level | "unknown";

function accountHealth({ status, at_risk, egress_block }: AccountQuota): AccountHealth {
  if (!status.logged_in || at_risk || egress_block || status.limit_reached) return "danger";
  const windows = [...status.rate_limits, ...status.limits.slice(1).flatMap((g) => g.windows)];
  return windows.length ? level(Math.max(...windows.map((w) => w.used_percent))) : "unknown";
}

/** 用量: one card per account — what is left in each limit window and when it resets. */
export function QuotaSection({ hostName }: { hostName?: string } = {}) {
  const quota = useQuota();
  const nodes = useSharedNodes();
  const perspective = useHubPerspective();
  const accounts = quota.data?.accounts ?? [];
  const hasRemoteNodes = (nodes.data ?? []).some((n) => !n.local);

  return (
    <section className="quota-section">
      {(hostName || hasRemoteNodes) && <p className="muted small">{hostName ? `当前主机：${hostName}` : "当前显示托管在中心 Hub 上的账号额度。"}</p>}
      <ErrorBox error={quota.error} />
      {quota.data && !accounts.length && (
        <p className="muted quota-empty">还没有账号。<a href="#/settings/services">去「设置 → AI 服务」添加</a></p>
      )}
      {accounts.length > 0 && (
        <div className="accounts accounts-deck">
          {accounts.map((a, i) => <AccountRow key={a.account.id} quota={a} perspective={perspective} color={seriesColor(i)} />)}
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
  const plugins = usePlugins();
  const perspective = useHubPerspective();
  // Antigravity, Cursor and CodeBuddy have one account, this machine's login: the hub says so.
  const multi = Boolean(plugins.data?.find((p) => p.name === provider)?.multi_account);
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
        {multi && !adding && (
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
      {multi && adding && (
        <AddAccount
          provider={provider}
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
              multi={multi}
              onChange={quota.reload}
            />
          ))}
        </div>
      )}
      {quota.data && !accounts.length && !adding && (
        <p
          className="setting-hint"
          title={multi ? "点右上角「添加账号」" : `先在${hubSubject(perspective)}登录 ${vendorName(provider)} 的 CLI`}
        >
          {multi ? `暂无 ${vendorName(provider)} 账号` : "未找到本机登录"}
        </p>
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
  multi,
  onChange,
}: {
  quota: AccountQuota;
  perspective: HubPerspective;
  /** The vendor takes several accounts; otherwise this is its one machine login. */
  multi: boolean;
  onChange: () => void;
}) {
  const { account, status, at_risk: atRisk, egress_block: blocked, self_check: selfCheck } = quota;
  const relay = account.api;
  const host = relayHint(relay?.base_url);
  const [login, setLogin] = useState<LoginStarted>();
  const [checking, setChecking] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editLabel, setEditLabel] = useState(account.label);
  const [editId, setEditId] = useState(account.id);
  const [editBase, setEditBase] = useState(relay?.base_url ?? "");
  const [editKey, setEditKey] = useState("");
  const [editModels, setEditModels] = useState(relay?.models.join("\n") ?? "");
  const [savingEdit, setSavingEdit] = useState(false);
  const [editError, setEditError] = useState<string>();
  const [error, setError] = useState<string>();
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
        : relay
          ? "未设置 Key"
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
    setEditBase(relay?.base_url ?? "");
    setEditKey("");
    setEditModels(relay?.models.join("\n") ?? "");
    setEditError(undefined);
    setEditing(true);
  }

  async function saveEdit(e: FormEvent) {
    e.preventDefault();
    const nextLabel = editLabel.trim();
    const nextId = editId.trim();
    if (!nextLabel || !nextId) {
      setEditError("名称和 ID 都不能为空");
      return;
    }
    const nextBase = editBase.trim();
    const nextModels = parseModelList(editModels);
    if (relay && !nextBase) {
      setEditError("地址不能为空");
      return;
    }
    const apiChange = relay
      ? {
          base_url: nextBase !== relay.base_url ? nextBase : undefined,
          key: editKey.trim() || undefined,
          models: nextModels.join("\n") !== relay.models.join("\n") ? nextModels : undefined,
        }
      : undefined;
    const apiChanged = apiChange && Object.values(apiChange).some((v) => v !== undefined);
    setSavingEdit(true);
    setEditError(undefined);
    try {
      await api.updateAccount(account.id, {
        id: nextId !== account.id ? nextId : undefined,
        label: nextLabel !== account.label ? nextLabel : undefined,
        api: apiChanged ? apiChange : undefined,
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
  const checkDetail = checkBadge ? [checkBadge.label, selfCheck?.message, checkSeconds].filter(Boolean).join(" · ") : undefined;
  // A result older than RECENT_CHECK_MS is no news: it moves to the dot's hover tip.
  const checkLine = isChecking ? "正在自检…" : checkDetail && checkIsRecent(selfCheck?.checked_at) ? checkDetail : undefined;
  const checkTip = checkDetail ? lastCheckTip(selfCheck?.checked_at, checkDetail) : undefined;
  // 已登录 is the dot's colour; any other state is said in words first. A relay shows its host.
  const meta = [statusTone === "ok" ? undefined : statusText, ...(relay ? [host] : [status.email, plan])]
    .filter(Boolean)
    .join(" · ");
  const details = [
    !relay && quota.models.length > 0 ? `${quota.models.length} 个模型` : undefined,
    quota.agents.length > 0 ? `${quota.agents.length} 个关联会话` : undefined,
    status.note ? withoutAddresses(status.note) : undefined,
  ]
    .filter(Boolean)
    .join(" · ");
  // A relay has no login: its key is set in 编辑. The machine login of a one-account vendor
  // is neither renamed nor removed here.
  const canLogin = !relay && !status.logged_in && !atRisk && !login;
  const loginTip = multi ? "账号已改由 CrossAgents 管理，重新登录一次" : `在${hubSubject(perspective)}登录 ${vendorName(account.provider)}`;
  const menu: MoreItem[] = [
    { key: "check", label: isChecking ? "自检中…" : "自检", disabled: !!atRisk || isChecking, onPick: () => void runSelfCheck() },
    ...(multi ? [{ key: "edit", label: "编辑", disabled: editing, onPick: openEdit }] : []),
    ...(relay ? [] : [{ key: "login", label: status.logged_in ? "重新登录" : "登录", disabled: !!atRisk, onPick: () => void startLogin() }]),
    ...(multi
      ? [
          {
            key: "remove",
            label: "移除",
            confirm: "再点一次移除",
            danger: true,
            onPick: () => void api.deleteAccount(account.id).then(onChange, (err) => setError(errorText(err))),
          },
        ]
      : []),
  ];

  return (
    <article className={`service-account-card${atRisk ? " is-risk" : blocked ? " is-blocked" : ""}`}>
      <div className="service-account-head">
        <span className={`service-account-dot ${statusTone}`} role="img" aria-label={statusText} title={checkTip ? `${statusText}\n${checkTip}` : statusText} />
        <strong className="service-account-name">{displayName}</strong>
        <span className="service-account-acts">
          {canLogin && (
            <button type="button" className="ghost small" title={loginTip} onClick={() => void startLogin()}>
              登录
            </button>
          )}
          <MoreMenu title={displayName} label={`${displayName} 的更多操作`} items={menu} />
        </span>
      </div>
      {meta && (
        <div className="service-account-meta" title={relay ? "中转：没有套餐和额度" : undefined}>
          {meta}
        </div>
      )}

      {atRisk && (
        <div className="account-alert danger">
          <span className="account-alert-title">风控暂停，不会自动重试</span>
          <span className="account-alert-text">{atRisk}</span>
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
          <span className="account-alert-title">出口变了，等你确认</span>
          <span className="account-alert-text">{blocked}</span>
        </div>
      )}

      {editing && (
        <form className="service-account-edit" onSubmit={(e) => void saveEdit(e)}>
          <div className="service-account-edit-fields">
            <Field label="名称">
              <input
                value={editLabel}
                onChange={(e) => setEditLabel(e.target.value)}
                required
                placeholder="工作账号"
              />
            </Field>
            <Field label="ID" hint="小写字母、数字和连字符。改了会同步到关联会话，运行中的会话要先停">
              <input
                value={editId}
                onChange={(e) => setEditId(e.target.value)}
                required
                placeholder="provider-name"
              />
            </Field>
            {relay && (
              <RelayFields
                base={editBase}
                onBase={setEditBase}
                keyValue={editKey}
                onKey={setEditKey}
                keyPlaceholder={relay.key_hint ? `••••${relay.key_hint}` : "未设置"}
                keyHint="留空不改"
                models={editModels}
                onModels={setEditModels}
              />
            )}
          </div>
          {/* The details a card no longer carries: models, sessions, the vendor's note. */}
          {details && <p className="setting-hint service-account-details">{details}</p>}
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

      {checkLine && (
        <div
          className={`service-account-check ${isChecking ? "" : (checkBadge?.cls ?? "")}`}
          title={checkTip}
        >
          {checkLine}
        </div>
      )}

      <ErrorBox error={error} />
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
  // A relay has no plan and no quota: its host instead of bars.
  const relay = Boolean(account.api);
  const host = relayHint(account.api?.base_url);
  const credits = status.credits;
  const balance = credits && (credits.has_credits || credits.unlimited)
    ? credits.unlimited ? "不限" : creditText(credits.balance) ?? "—"
    : null;
  const windows = status.rate_limits;
  const extraGroups = status.limits.slice(1).filter((g) => g.windows.length > 0);
  const hasWindows = windows.length > 0 || extraGroups.length > 0;
  const health = accountHealth(quota);
  const stateLabel = atRisk ? "风控暂停" : blocked ? "出口待确认"
    : !status.logged_in ? (relay ? "未设置 Key" : status.login_unknown ? "状态未知" : "未登录")
    : relay ? undefined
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
              {relay ? host && ` · ${host}` : plan && ` · ${plan}`}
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

        {!relay && status.logged_in && hasWindows && (
          <div className="account-meters">
            {windows.map((w) => <QuotaMeter key={w.name} window={w} reached={status.limit_reached} />)}
            {extraGroups.map((g) => g.windows.map((w) => (
              <QuotaMeter key={`${g.id}-${w.name}`} window={w} reached={g.reached} group={g.name ?? g.model ?? g.id} />
            )))}
          </div>
        )}
        {!relay && status.logged_in && !hasWindows && (
          <div className="account-missing">
            <span>{status.note ? "额度暂不可用" : "暂无额度数据"}</span>
          </div>
        )}
        {!relay && status.logged_in && balance != null && (
          <div className="account-balance" title="限额用完后从额外额度扣费">
            <span>额外额度</span><strong>{balance}</strong>
          </div>
        )}
        {!relay && status.logged_in && <ResetCredits credits={status.reset_credits} />}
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

type AccountKind = "login" | "relay";

/** 地址 · Key · 可用模型: a relay's fields, the same when adding and when editing. */
function RelayFields({
  base,
  onBase,
  keyValue,
  onKey,
  keyPlaceholder,
  keyHint,
  models,
  onModels,
}: {
  base: string;
  onBase: (v: string) => void;
  keyValue: string;
  onKey: (v: string) => void;
  keyPlaceholder: string;
  keyHint?: string;
  models: string;
  onModels: (v: string) => void;
}) {
  return (
    <>
      <Field label="地址" hint="中转的 API 地址，含版本路径">
        <input
          value={base}
          onChange={(e) => onBase(e.target.value)}
          required
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
          placeholder="https://relay.example.com/v1"
        />
      </Field>
      <Field label="Key" hint={keyHint ? `${keyHint}；只存在中心，不会再显示` : "只存在中心，不会再显示"}>
        <input
          type="password"
          value={keyValue}
          onChange={(e) => onKey(e.target.value)}
          autoComplete="new-password"
          spellCheck={false}
          placeholder={keyPlaceholder}
        />
      </Field>
      <div className="account-form-wide">
        <Field label="可用模型" hint="选填，一行一个；留空用该服务自带的模型列表">
          <textarea value={models} onChange={(e) => onModels(e.target.value)} rows={3} spellCheck={false} placeholder="claude-sonnet-4-5" />
        </Field>
      </div>
    </>
  );
}

function AddAccount({
  provider,
  existingIds = [],
  perspective,
  onDone,
}: {
  provider: string;
  existingIds?: string[];
  perspective: HubPerspective;
  onDone: () => void;
}) {
  const relayable = RELAY_VENDORS.includes(provider);
  const [kind, setKind] = useState<AccountKind>("login");
  const [label, setLabel] = useState("");
  const [base, setBase] = useState("");
  const [key, setKey] = useState("");
  const [models, setModels] = useState("");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const relay = relayable && kind === "relay";

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      const account = await api.createAccount({
        id: suggestAccountId(relay ? `${provider}-relay` : provider, label, existingIds),
        provider,
        label: label.trim() || null,
        home: null,
        ...(relay ? { api: { base_url: base.trim(), key: key.trim(), models: parseModelList(models) } } : {}),
      });
      // A fresh login home starts logged out: open the login right away.
      if (!relay) {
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

  const ready = relay ? Boolean(label.trim() && base.trim() && key.trim()) : true;

  return (
    <form className="card form account-form" onSubmit={submit}>
      {relayable && (
        <div className="segmented small" role="radiogroup" aria-label="账号类型">
          {(
            [
              ["login", "登录账号", `打开 ${vendorName(provider)} 的登录页`],
              ["relay", "中转 / API", "填中转地址和 Key，不用登录"],
            ] as const
          ).map(([value, text, tip]) => (
            <button
              key={value}
              type="button"
              role="radio"
              aria-checked={kind === value}
              className={kind === value ? "active" : undefined}
              title={tip}
              onClick={() => setKind(value)}
            >
              {text}
            </button>
          ))}
        </div>
      )}
      <div className="account-form-fields">
        <Field
          label="名称"
          hint={perspective.remote ? `账号存在 ${hubSubject(perspective)} 上` : undefined}
        >
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            required={relay}
            placeholder={relay ? "公司中转" : "工作账号"}
          />
        </Field>
        {relay && (
          <RelayFields
            base={base}
            onBase={setBase}
            keyValue={key}
            onKey={setKey}
            keyPlaceholder="sk-…"
            models={models}
            onModels={setModels}
          />
        )}
      </div>
      <ErrorBox error={error} />
      <div className="row">
        <button type="submit" className="primary" disabled={busy || !ready} title={relay ? undefined : "添加后打开登录页"}>
          {busy ? "添加中…" : relay ? "添加" : "添加并登录"}
        </button>
        <button type="button" className="ghost" onClick={onDone}>
          取消
        </button>
      </div>
    </form>
  );
}
