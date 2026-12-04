import { Info } from "lucide-react";
import styles from "./InfoTip.module.css";

/** A short explanation. Embedded menu rows expose the same text on their parent control. */
export function InfoTip({ text, focusable = true, label }: { text: string; focusable?: boolean; label?: string }) {
  const props = {
    className: `info-tip ${styles.btn}`,
    "data-tooltip": text,
    "data-info-tip": "",
    "aria-label": label ?? text,
  };
  const icon = <Info size={13} strokeWidth={1.75} aria-hidden="true" />;
  return focusable
    ? <button {...props} type="button" aria-expanded={false}>{icon}</button>
    : <span {...props}>{icon}</span>;
}
