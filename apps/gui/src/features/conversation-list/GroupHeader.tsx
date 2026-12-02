// The head of a group of rows: 置顶, a project's name, 其他; 已归档 folds.
import type { PointerEvent } from "react";
import { ChevronDown, ChevronRight, Folder, Plus } from "lucide-react";
import { PinIcon } from "../../ui/PinIcon";
import styles from "./GroupHeader.module.css";

export type GroupHeaderProps = {
  name: string;
  icon?: "pin" | "folder" | "none";
  /** A head that folds its group; `open` says whether the rows show. */
  fold?: { open: boolean; count?: number; onToggle: () => void; onPointerDown?: (e: PointerEvent<HTMLButtonElement>) => void };
  /** Quick action on the right (e.g. start a new conversation in this project folder). */
  action?: { label: string; onClick: () => void };
};

export function GroupHeader({ name, icon = "none", fold, action }: GroupHeaderProps) {
  if (fold) {
    const isFolder = icon === "folder";
    const chevron = fold.open ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />;
    return (
      <div className={`${styles.row} ${isFolder ? styles.folderRow : ""}`}>
        <button
          type="button"
          className={`${styles.head} ${isFolder ? styles.folderHead : ""}`}
          onClick={fold.onToggle}
          onPointerDown={fold.onPointerDown}
          aria-expanded={fold.open}
        >
          {isFolder ? (
            <span className={styles.iconSlot} aria-hidden="true">
              <span className={styles.folderIcon}><Folder size={15} /></span>
              <span className={styles.chevronIcon}>{chevron}</span>
            </span>
          ) : (
            <span className={styles.iconSlot} aria-hidden="true">{chevron}</span>
          )}
          <span className={styles.name}>{name}</span>
          {fold.count !== undefined && <span className={styles.count}>{fold.count}</span>}
        </button>
        {action && (
          <button
            type="button"
            className={styles.action}
            data-no-drag
            onClick={action.onClick}
            title={action.label}
            aria-label={action.label}
          >
            <Plus size={14} aria-hidden="true" />
          </button>
        )}
      </div>
    );
  }
  return (
    <h3 className={styles.head}>
      {icon === "pin" ? <PinIcon size={13} /> : icon === "folder" ? <Folder size={15} aria-hidden="true" /> : null}
      <span className={styles.name}>{name}</span>
    </h3>
  );
}
