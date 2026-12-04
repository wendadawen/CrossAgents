// 用量: each account's subscription quota; account management for 设置 → AI 服务.

import { useLayoutEffect, useRef } from "react";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { RateWindow } from "@bindings/RateWindow";
import type { ResetCredit } from "@bindings/ResetCredit";
import { relayHint } from "../lib/accounts";
import { vendorName } from "../lib/brands";
import { creditText, level, planLabel, resetText, windowLabel, type Level } from "../lib/quota";
import { prefetchQuota, useQuota } from "../lib/quotaStore";
import { DetailDisclosure } from "../ui/DetailDisclosure";
import { ErrorBox, VendorMark } from "../ui";
import styles from "./Quota.module.css";

export { prefetchQuota, useQuota };
export { VendorAccountsSection } from "./services/VendorAccountsPage";

type AccountHealth = Level | "unknown";

function accountHealth({ status, at_risk, egress_block }: AccountQuota): AccountHealth {
  if (!status.logged_in || at_risk || egress_block || status.limit_reached) return "danger";
  const windows = [...status.rate_limits, ...status.limits.slice(1).flatMap((g) => g.windows)];
  return windows.length ? level(Math.max(...windows.map((w) => w.used_percent))) : "unknown";
}

/** 用量: one card per account — what is left in each limit window and when it resets. */
export function QuotaSection({ hostName }: { hostName?: string } = {}) {
  const quota = useQuota();
  const accounts = quota.data?.accounts ?? [];

  return (
    <section className={styles.quotaSection}>
      {hostName && <p className="muted small">当前 Hub：{hostName}</p>}
      <ErrorBox error={quota.error} />
      {quota.data && !accounts.length && (
        <p className={`muted ${styles.quotaEmpty}`}>还没有账号。<a href="#/settings/services">去「设置 → AI 服务」添加</a></p>
      )}
      {accounts.length > 0 && (
        <div className={`${styles.accounts} ${styles.accountsDeck}`}>
          {accounts.map((a, i) => <AccountRow key={a.account.id} quota={a} color={seriesColor(i)} />)}
        </div>
      )}
    </section>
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
  const barRef = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (barRef.current) barRef.current.style.width = `${value}%`;
  }, [value]);

  return (
    <div className={styles.accountMeter}>
      <div className={styles.accountMeterHeading}>
        <span className={styles.accountMeterName}>{name}</span>
        <span className={`${styles.accountMeterValue} ${styles[tone] ?? ""}`}>{amount}</span>
      </div>
      <div className={`${styles.quotaBar} ${styles.accountMeterBar} ${styles[tone] ?? ""}`} role="progressbar" aria-label={name} aria-valuenow={value} aria-valuetext={amount}>
        <span ref={barRef} />
      </div>
      {reset && w.resets_at && <DetailDisclosure mode="sheet" triggerClassName={styles.accountMeterReset} summary={reset} label="重置时间" detail={w.resets_at} />}
    </div>
  );
}

/** One account on 用量: identity and plan, a bar per limit window, extra credits, reset credits, one-line alerts. */
function AccountRow({ quota, color }: { quota: AccountQuota; color: string }) {
  const { account, status, at_risk: atRisk, egress_block: blocked } = quota;
  const vendorRef = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (vendorRef.current) vendorRef.current.style.borderColor = color;
  }, [color]);
  const name = account.label?.trim() || account.id;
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
    <article className={`${styles.accountRow} ${atRisk ? styles.isRisk : blocked ? styles.isBlocked : ""}`}>
      <div className={styles.accountSummary}>
        <header className={styles.accountHeading}>
          <span className={styles.accountVendor} ref={vendorRef}>
            <VendorMark plugin={account.provider} size={19} />
          </span>
          <div className={styles.accountIdentity}>
            <h3 className={styles.accountName}>{name}</h3>
            <p className={styles.accountMeta}>
              {vendorName(account.provider)}
              {relay ? host && ` · ${host}` : plan && ` · ${plan}`}
            </p>
          </div>
          {stateLabel && <span className={`${styles.health} ${styles[blocked && !atRisk ? "warn" : health] ?? ""}`}>{stateLabel}</span>}
        </header>

        {atRisk && (
          <DetailDisclosure mode="sheet" triggerClassName={`${styles.accountAlertLine} ${styles.danger}`}
            summary="风控暂停：完成厂商验证后到「AI 服务」重新启用" label="风控暂停" detail={atRisk} />
        )}
        {blocked && !atRisk && (
          <DetailDisclosure mode="sheet" triggerClassName={`${styles.accountAlertLine} ${styles.warn}`}
            summary="出口变了：在通知里选择允许" label="出口待确认" detail={blocked} />
        )}

        {!relay && status.logged_in && hasWindows && (
          <div className={styles.accountMeters}>
            {windows.map((w) => <QuotaMeter key={w.name} window={w} reached={status.limit_reached} />)}
            {extraGroups.map((g) => g.windows.map((w) => (
              <QuotaMeter key={`${g.id}-${w.name}`} window={w} reached={g.reached} group={g.name ?? g.model ?? g.id} />
            )))}
          </div>
        )}
        {!relay && status.logged_in && !hasWindows && (
          <div className={styles.accountMissing}>
            {status.note ? <DetailDisclosure summary="额度暂不可用" detail={status.note} /> : <span>暂无额度数据</span>}
          </div>
        )}
        {!relay && status.logged_in && balance != null && (
          <div className={styles.accountBalance} title="限额用完后从额外额度扣费">
            <span>额外额度</span><strong>{balance}</strong>
          </div>
        )}
        {!relay && status.logged_in && <ResetCredits credits={status.reset_credits} />}
      </div>
    </article>
  );
}

/** "额度重置券 · 3 张可用 · 最早 11月21日 过期", with the original credit descriptions on demand. */
function ResetCredits({ credits }: { credits: ResetCredit[] }) {
  const available = credits.filter((c) => c.status === "available");
  if (!available.length) return null;
  const soonest = available
    .map((c) => c.expires_at)
    .filter((d): d is string => !!d)
    .sort()[0];
  const date = soonest ? new Date(soonest) : undefined;
  return (
    <div className={styles.accountBalance}>
      <div>
        <DetailDisclosure mode="sheet" summary="额度重置券" label="额度重置券"
          detail={available.map((c) => `${c.title}${c.description ? ` — ${c.description}` : ""}`).join("\n")} />
        <div className={styles.quotaSub}>用一张可以把限额清零，在 Codex 里使用</div>
      </div>
      <strong>
        {available.length} 张可用{date ? ` · 最早 ${date.getMonth() + 1}月${date.getDate()}日过期` : ""}
      </strong>
    </div>
  );
}

/** "466", "1,234.5": credits as people read them. */
const creditNumber = (x: number) => x.toLocaleString(undefined, { maximumFractionDigits: 2 });
