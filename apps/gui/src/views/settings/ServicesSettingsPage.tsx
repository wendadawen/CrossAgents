import { useState } from "react";
import { NetworkPage } from "../Network";
import { QuotaSection } from "../Quota";
import { ServicesPage } from "../Services";
import styles from "../Settings.module.css";

type ServicesTab = "services" | "quota" | "proxy";

const TABS: { key: ServicesTab; label: string }[] = [
  { key: "services", label: "AI 服务" },
  { key: "quota", label: "用量" },
  { key: "proxy", label: "代理" },
];

/** Consolidated `AI 服务与用量` settings page: CLI/accounts/models, quota meters, and proxy/IP. */
export function ServicesSettingsPage({ hostName }: { hostName?: string }) {
  const [tab, setTab] = useState<ServicesTab>("services");

  return (
    <div className={styles.subPage}>
      <div className={`segmented ${styles.subTabs}`} role="tablist" aria-label="AI 服务与用量分类">
        {TABS.map((item) => (
          <button
            key={item.key}
            type="button"
            role="tab"
            aria-selected={tab === item.key}
            className={tab === item.key ? "active" : undefined}
            onClick={() => setTab(item.key)}
          >
            {item.label}
          </button>
        ))}
      </div>

      {tab === "services" && <ServicesPage />}
      {tab === "quota" && <QuotaSection hostName={hostName} />}
      {tab === "proxy" && <NetworkPage />}
    </div>
  );
}
