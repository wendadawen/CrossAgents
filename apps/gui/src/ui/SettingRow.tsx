import type { ReactNode } from "react";
import { InfoTip } from "../components";
import styles from "./SettingRow.module.css";

export type SettingRowProps = {
  label: ReactNode;
  hint?: ReactNode;
  tip?: string;
  monoHint?: boolean;
  className?: string;
  children?: ReactNode;
};

/**
 * Scoped setting row primitive compatible with `.setting-card` and `.model-grid`
 * containers while isolating internal label/hint/control layout in a CSS Module.
 */
export function SettingRow({
  label,
  hint,
  tip,
  monoHint = false,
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
        {hint !== undefined && hint !== null && hint !== false && (
          <div className={monoHint ? `setting-hint mono ${styles.rowHintMono}` : `setting-hint ${styles.rowHint}`}>
            {hint}
          </div>
        )}
      </div>
      {children !== undefined && children !== null && <div className={styles.rowControl}>{children}</div>}
    </div>
  );
}
