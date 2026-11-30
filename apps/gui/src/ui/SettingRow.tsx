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
/**
 * A plain-text hint is an explanation: it goes into the label's info tip, not under it. A hint
 * that is data (monoHint: a model id, a path) or a node (a status) stays on the line.
 */
export function SettingRow({
  label,
  hint,
  tip,
  monoHint = false,
  className,
  children,
}: SettingRowProps) {
  const explain = typeof hint === "string" && !monoHint;
  const tipText = [tip, explain ? hint : undefined].filter(Boolean).join("\n");
  const shown = explain ? undefined : hint;
  return (
    <div className={className ? `setting-line ${styles.row} ${className}` : `setting-line ${styles.row}`}>
      <div className={styles.rowBody}>
        <div className={`setting-label ${styles.rowLabel}`}>
          {label}
          {tipText && <InfoTip text={tipText} />}
        </div>
        {shown !== undefined && shown !== null && shown !== false && (
          <div className={monoHint ? `setting-hint mono ${styles.rowHintMono}` : `setting-hint ${styles.rowHint}`}>
            {shown}
          </div>
        )}
      </div>
      {children !== undefined && children !== null && <div className={styles.rowControl}>{children}</div>}
    </div>
  );
}
