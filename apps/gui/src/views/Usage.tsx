import { QuotaSection } from "./Quota";
import "../usage.css";

/** 用量: only the subscriptions — what is left on each account and when it resets. */
export function UsageView() {
  return (
    <div className="ca-pg">
      <div className="ca-pg-in usage-page">
        <h1 className="ca-pg-title">用量</h1>
        <QuotaSection />
      </div>
    </div>
  );
}
