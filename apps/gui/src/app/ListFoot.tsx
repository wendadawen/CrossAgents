import { SlidersHorizontal } from "lucide-react";
import styles from "./ListFoot.module.css";

/** The foot of the list column: 设置 (the old icon bar's gear moved here, docs/design/v5 README §2.1). */
export function ListFoot({ current }: { current: boolean }) {
  return (
    <div className={styles.foot}>
      <a href="#/settings" className={`${styles.row} ${current ? styles.on : ""}`} aria-current={current ? "page" : undefined}>
        <SlidersHorizontal size={16} strokeWidth={1.8} aria-hidden="true" />
        <span>设置</span>
      </a>
    </div>
  );
}
