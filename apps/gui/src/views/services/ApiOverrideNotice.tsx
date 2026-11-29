import type { AccountQuota } from "@bindings/AccountQuota";
import "./ApiOverrideNotice.css";

/**
 * Accounts whose model requests go to an API override (a base URL or key in
 * `settings.json` or the hub's environment) instead of the subscription login. The note
 * says where, and never shows a credential.
 */
export function ApiOverrideNotice({ accounts }: { accounts: AccountQuota[] }) {
  const overridden = accounts.filter((a) => a.status.auth_mode === "api_override" && a.status.note);
  if (!overridden.length) return null;
  return (
    <section className="api-override-notice" aria-label="API 覆盖">
      {overridden.map((a) => (
        <p key={a.account.id}>
          <span className="chip small warn">API 覆盖</span>{" "}
          <strong>{a.account.label || a.account.id}</strong>：{a.status.note}
        </p>
      ))}
    </section>
  );
}
