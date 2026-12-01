// One conversation in the list: its title, and at the right either
// a dot (等你 / 在做 / 失败; at most one) or, when nothing is going on, only the time. A team
// conversation is a row like any other. On a pointer a ⋯ shows on hover; on a touch screen a long
// press opens the menu (the gesture lives in useRowGestures, the menu in the page).
import { MoreHorizontal } from "lucide-react";
import type { HTMLAttributes, MouseEvent } from "react";
import { WorkTitleEditor } from "../../lib/WorkTitleEditor";
import { Dot } from "../../ui/Dot";
import type { Status } from "../../ui/Status";
import type { ConversationDot, ConversationRow as RowModel } from "./model";
import styles from "./ConversationRow.module.css";

const DOT_STATUS: Record<Exclude<ConversationDot, "none">, Status> = { wait: "wait", failed: "bad", busy: "doing" };
const DOT_CLASS: Record<Exclude<ConversationDot, "none">, string> = { wait: styles.dotWait, failed: styles.dotFailed, busy: styles.dotBusy };

export type ConversationRowProps = {
  row: RowModel;
  selected: boolean;
  editing: boolean;
  dragging?: boolean;
  /** Where the dragged row would land relative to this one. */
  dropMark?: "before" | "after" | null;
  /** Pointer handlers of the gesture (long press, drag), spread on the row. */
  gesture?: HTMLAttributes<HTMLElement>;
  /** Alt+↑ / Alt+↓ on the focused row: move it one place up (-1) or down (1). */
  onNudge?: (row: RowModel, dir: -1 | 1) => void;
  onMenu: (row: RowModel, anchor: HTMLElement) => void;
  onRename: (row: RowModel, title: string) => void;
  onEndRename: () => void;
};

export function ConversationRow({ row, selected, editing, dragging, dropMark, gesture, onNudge, onMenu, onRename, onEndRename }: ConversationRowProps) {
  const cls = [styles.row, selected ? styles.selected : "", dragging ? styles.dragging : "", dropMark ? styles[dropMark] : ""].filter(Boolean).join(" ");
  const subParts: string[] = [];
  if (row.kind === "team") subParts.push("团队");
  if (row.pinned && row.projectName) subParts.push(row.projectName);
  if (row.modelLabel) subParts.push(row.modelLabel);
  const subtitle = subParts.join(" · ");
  const more = (e: MouseEvent<HTMLButtonElement>) => {
    e.preventDefault();
    onMenu(row, e.currentTarget);
  };
  return (
    <div
      className={cls}
      data-row-key={row.key}
      onKeyDown={(e) => {
        if (!onNudge || editing || !e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
        e.preventDefault();
        onNudge(row, e.key === "ArrowUp" ? -1 : 1);
      }}
      onContextMenu={(e) => {
        if (editing) return;
        e.preventDefault();
        onMenu(row, e.currentTarget);
      }}
      {...(editing ? {} : gesture)}
    >
      {editing ? (
        <WorkTitleEditor className={styles.rename} label="对话名称" value={row.title} onSave={(title) => onRename(row, title)} onCancel={onEndRename} />
      ) : (
        <>
          <a className={styles.open} href={row.route} draggable={false} aria-current={selected ? "page" : undefined} title={row.title}>
            <span className={styles.main}>
              <span className={styles.title}>{row.title}</span>
              {subtitle && <span className={styles.sub}>{subtitle}</span>}
            </span>
            <span className={styles.mark}>
              {row.dot !== "none" ? (
                <span className={`${styles.dotBadge} ${DOT_CLASS[row.dot]}`}>
                  <Dot status={DOT_STATUS[row.dot]} label={row.dotWord} />
                  <span className={styles.dotWord}>{row.dotWord}</span>
                </span>
              ) : (
                <time className={styles.time} dateTime={row.updatedAt} title={row.updatedAt}>{row.timeText}</time>
              )}
            </span>
          </a>
          <button type="button" className={styles.more} onClick={more} aria-label={`更多：${row.title}`} aria-haspopup="menu">
            <MoreHorizontal size={16} aria-hidden="true" />
          </button>
        </>
      )}
    </div>
  );
}
