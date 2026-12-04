import type { ReactNode } from "react";
import { InfoTip } from "./InfoTip";
import styles from "./SettingRow.module.css";

export type SettingValue = (
  | { kind: "text"; text: string }
  | { kind: "mono"; text: string; badge?: ReactNode }
  | { kind: "status"; content: ReactNode }
) & { placement?: "end" };

export type SettingRowProps = {
  label: ReactNode;
  descriptionTip?: string;
  value?: SettingValue;
  control?: ReactNode;
  className?: string;
  "data-role"?: string;
  "data-host-id"?: string;
};

/** Visible data can wrap; explanations open on demand. Controls have their own wrapping track. */
export function SettingRow({
  label,
  descriptionTip,
  value,
  control,
  className,
  "data-role": role,
  "data-host-id": hostId,
}: SettingRowProps) {
  const renderedValue = value && (
    <div
      data-setting-value={value.kind}
      className={`${styles.rowValue} ${value.kind === "mono" ? styles.mono : ""} ${value.placement === "end" ? styles.endValue : ""}`}
    >
      {value.kind === "status" ? value.content : value.text}
      {value.kind === "mono" && value.badge}
    </div>
  );
  return (
    <div
      data-setting-row=""
      data-role={role}
      data-host-id={hostId}
      className={className ? `${styles.row} ${className}` : styles.row}
    >
      <div className={styles.rowBody} data-setting-body="">
        <div className={styles.rowLabel} data-setting-label="">
          {typeof label === "string" ? <span>{label}</span> : label}
          {descriptionTip && <InfoTip text={descriptionTip} />}
        </div>
        {value?.placement !== "end" && renderedValue}
      </div>
      {value?.placement === "end" && renderedValue}
      {control != null && control !== false && (
        <div className={styles.rowControl} data-setting-control="">{control}</div>
      )}
    </div>
  );
}
