import { useEffect, useState } from "react";
import { usePlugins } from "../../state/hub";
import { vendorName } from "../../lib/brands";
import { useQuota } from "../../lib/quotaStore";
import { AddAccount } from "./AccountForms";
import { ServiceAccountCard } from "./ServiceAccountCard";
import styles from "./Services.module.css";

/**
 * Per-vendor account management (add, edit identity/id, per-account self-check, login, remove),
 * hosted inside 设置 → AI 服务与用量. Quota meters live strictly in QuotaSection (用量).
 */
export function VendorAccountsSection({ provider }: { provider: string }) {
  const quota = useQuota();
  const plugins = usePlugins();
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
        <div className={`error ${styles.errorBannerRow}`} role="alert">
          <span className={styles.errorBannerText}>{visibleError}</span>
          <div className={styles.errorBannerActions}>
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
          onDone={() => (setAdding(false), quota.reload())}
        />
      )}
      {accounts.length > 0 && (
        <div className={styles.serviceAccountList}>
          {accounts.map((a) => (
            <ServiceAccountCard
              key={a.account.id}
              quota={a}
              multi={multi}
              onChange={quota.reload}
            />
          ))}
        </div>
      )}
      {quota.data && !accounts.length && !adding && (
        <p
          className="setting-hint"
          title={multi ? "点右上角「添加账号」" : `先在当前 Hub 所在机器登录 ${vendorName(provider)} 的 CLI`}
        >
          {multi ? `暂无 ${vendorName(provider)} 账号` : "未在这台机器上找到登录"}
        </p>
      )}
    </section>
  );
}
