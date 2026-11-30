// The head of a group of rows: 置顶, a project's name, 不在项目里; 已归档 folds (docs/design/v5 README §2.2).
import { ChevronDown, ChevronRight, Folder } from "lucide-react";
import { PinIcon } from "../../ui/PinIcon";
import styles from "./GroupHeader.module.css";

export type GroupHeaderProps = {
  name: string;
  icon?: "pin" | "folder" | "none";
  /** A head that folds its group; `open` says whether the rows show. */
  fold?: { open: boolean; count: number; onToggle: () => void };
};

export function GroupHeader({ name, icon = "none", fold }: GroupHeaderProps) {
  if (fold) {
    return (
      <button type="button" className={styles.head} onClick={fold.onToggle} aria-expanded={fold.open}>
        {fold.open ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
        <span className={styles.name}>{name}</span>
        <span className={styles.count}>{fold.count}</span>
      </button>
    );
  }
  return (
    <h3 className={styles.head}>
      {icon === "pin" ? <PinIcon size={14} /> : icon === "folder" ? <Folder size={14} aria-hidden="true" /> : null}
      <span className={styles.name}>{name}</span>
    </h3>
  );
}
