import type { AccountQuota } from "@bindings/AccountQuota";
import { withoutAddresses } from "./redact";
import "./ApiOverrideNotice.css";

/**
 * Accounts whose model requests go to an API override (a base URL or key in
 * `settings.json` or the hub's environment) instead of the subscription login. The note
 * says what kind of route it is; it never shows an address or a credential.
 */
export function ApiOverrideNotice({ accounts }: { accounts: AccountQuota[] }) {
  const overridden = accounts.filter((a) => a.status.auth_mode === "api_override" && a.status.note);
  if (!overridden.length) return null;
  return (
    <section className="api-override-notice" aria-label="中转">
      {overridden.map((a) => (
        <p key={a.account.id}>
          <span className="api-override-flag">中转</span>
          <strong>{a.account.label || a.account.id}</strong>
          <span>{withoutAddresses(a.status.note ?? "")}</span>
        </p>
      ))}
    </section>
  );
}
