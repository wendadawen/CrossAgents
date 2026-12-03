import type { ReactNode } from "react";
import { InfoTip } from "./InfoTip";
import styles from "./SettingRow.module.css";

export type SettingRowProps = {
  label: ReactNode;
  tip?: string;
  className?: string;
  children?: ReactNode;
} & (
  | { hint?: never; monoHint?: never }
  | { hint: string; monoHint: true }
);

/**
 * `tip` is explanatory copy shown on demand. The explicit mono hint is visible data
 * such as a model ID.
 */
export function SettingRow({
  label,
  hint,
  tip,
  className,
  children,
}: SettingRowProps) {
  return (
    <div className={className ? `setting-line ${styles.row} ${className}` : `setting-line ${styles.row}`}>
      <div className={styles.rowBody}>
        <div className={`setting-label ${styles.rowLabel}`}>
          {label}
          {tip && <InfoTip text={tip} />}
        </div>
        {hint !== undefined && (
          <div className={`setting-hint mono ${styles.rowHintMono}`}>
            {hint}
          </div>
        )}
      </div>
      {children !== undefined && children !== null && <div className={styles.rowControl}>{children}</div>}
    </div>
  );
}
