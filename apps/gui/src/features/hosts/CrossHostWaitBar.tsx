import { ArrowRight } from "lucide-react";
import type { HostSummary } from "../../state/hostTypes";
import { crossHostWaitLabel } from "./model";
import styles from "./CrossHostWaitBar.module.css";

export type CrossHostWaitBarProps = {
  hosts: readonly HostSummary[];
  total: number;
  onSwitch: (hostId: string) => void;
};

/** Compact amber banner surfacing background hosts that have items waiting for the user. */
export function CrossHostWaitBar({ hosts, total, onSwitch }: CrossHostWaitBarProps) {
  const label = crossHostWaitLabel(hosts, total);
  if (!label || hosts.length === 0) return null;

  const target = hosts[0];
  return (
    <button
      type="button"
      className={styles.bar}
      onClick={() => onSwitch(target.id)}
      title={`切换到 ${target.name}`}
    >
      <span className={styles.dot} aria-hidden="true" />
      <span className={styles.text}>{label}</span>
      <span className={styles.cta}>
        前往
        <ArrowRight size={13} strokeWidth={1.75} aria-hidden="true" />
      </span>
    </button>
  );
}
