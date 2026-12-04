import { useEffect, useRef, useState, type FormEvent } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { LoginStarted } from "@bindings/LoginStarted";
import { errorText } from "../../lib/apiClient";
import { deleteServiceAccount, loginServiceAccount, rearmServiceAccount, selfCheckServiceAccount, updateServiceAccount } from "./useServiceActions";
import { parseModelList, relayHint } from "../../lib/accounts";
import { vendorName } from "../../lib/brands";
import { planLabel } from "../../lib/quota";
import { useArmed } from "../../lib/useArmed";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { ErrorBox, Field, Icon, OneLine } from "../../ui";
import { MoreMenu, type MoreItem } from "../../ui/Menu";
import { presentSelfCheck } from "../../ui/selfCheck";
import { RelayFields } from "./AccountForms";
import { withoutAddresses } from "./redact";
import styles from "./Services.module.css";

const DOT_TONES: Record<string, string> = {
  ok: styles.serviceAccountDotOk,
  warn: styles.serviceAccountDotWarn,
  danger: styles.serviceAccountDotDanger,
};

const CHECK_TONES: Record<string, string> = {
  warn: styles.serviceAccountCheckWarn,
  danger: styles.serviceAccountCheckDanger,
};

function selfCheckTone(status?: string | null) {
  switch (status) {
    case "ok":
      return "ok";
    case "auth_required":
    case "quota_error":
    case "network_error":
      return "warn";
    default:
      return "danger";
  }
}

/**
 * Focused account management card inside 设置 → AI 服务: identity, display name/ID editing,
 * per-account self-check, login, and removal — free of quota bars or TokenUsage charts.
 */
export function ServiceAccountCard({
  quota,
  multi,
  onChange,
}: {
  quota: AccountQuota;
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

  const displayName = account.label?.trim() || account.id;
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
      await updateServiceAccount(account.id, {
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
      await selfCheckServiceAccount(account.id);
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
      await rearmServiceAccount(account.id);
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
      setLogin(await loginServiceAccount(account.id));
    } catch (err) {
      setError(errorText(err));
    }
  }

  const checkTone = selfCheckTone(selfCheck?.status);
  const check = presentSelfCheck({
    checking: isChecking, status: selfCheck?.status, checkedAt: selfCheck?.checked_at,
    message: selfCheck?.message, latencyMs: selfCheck?.latency_ms,
  });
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
  const loginTip = multi ? "账号已改由 CrossAgents 管理，重新登录一次" : `在当前 Hub 所在机器登录 ${vendorName(account.provider)}`;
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
            onPick: () => void deleteServiceAccount(account.id).then(onChange, (err) => setError(errorText(err))),
          },
        ]
      : []),
  ];

  return (
    <article className={`${styles.serviceAccountCard}${atRisk ? ` ${styles.serviceAccountRisk}` : blocked ? ` ${styles.serviceAccountBlocked}` : ""}`}>
      <div className={styles.serviceAccountHead}>
        {!check.line && check.detail ? (
          <DetailDisclosure mode="sheet" triggerClassName="ghost icon small" label={statusText}
            summary={<span className={`${styles.serviceAccountDot} ${DOT_TONES[statusTone] ?? ""}`.trim()} aria-hidden="true" />} detail={check.detail} />
        ) : (
          <span className={`${styles.serviceAccountDot} ${DOT_TONES[statusTone] ?? ""}`.trim()} role="img" aria-label={statusText} title={statusText} />
        )}
        <strong className={styles.serviceAccountName}>{displayName}</strong>
        <span className={styles.serviceAccountActs}>
          {canLogin && (
            <button type="button" className="ghost small" title={loginTip} onClick={() => void startLogin()}>
              登录
            </button>
          )}
          <MoreMenu title={displayName} label={`${displayName} 的更多操作`} items={menu} />
        </span>
      </div>
      {meta && (
        <div className={styles.serviceAccountMeta} title={relay ? "中转：没有套餐和额度" : undefined}>
          {meta}
        </div>
      )}

      {atRisk && (
        <div className="account-alert danger">
          <span className="account-alert-title">风控暂停，不会自动重试</span>
          <DetailDisclosure summary="查看原因" detail={atRisk} />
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
          <DetailDisclosure summary="查看原因" detail={blocked} />
        </div>
      )}

      {editing && (
        <form className={styles.serviceAccountEdit} onSubmit={(e) => void saveEdit(e)}>
          <div className={styles.serviceAccountEditFields}>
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
          {details && <p className={`setting-hint ${styles.serviceAccountDetails}`}>{details}</p>}
          <ErrorBox error={editError} />
          <div className={styles.serviceAccountEditActions}>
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
            <DetailDisclosure summary="已打开授权页，完成授权后会自动变成已登录。" detail={login.command} />
          )}
        </div>
      )}

      {check.line && (
        <div
          className={`${styles.serviceAccountCheck} ${isChecking ? "" : (CHECK_TONES[checkTone] ?? "")}`.trim()}
        >
          {!isChecking && check.detail ? (
            <OneLine tone={checkTone} icon={<Icon name="info" size={13} />} title={check.line}>{check.detail}</OneLine>
          ) : check.line}
        </div>
      )}

      <ErrorBox error={error} />
    </article>
  );
}
