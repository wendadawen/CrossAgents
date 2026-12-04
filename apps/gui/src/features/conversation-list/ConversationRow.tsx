// One conversation in the list: compact Cursor-style single-line row with left status dot rail,
// fade-masked title, compact time on the right, and hover ⋯ menu. Extra metadata (model, team,
// project) lives in the hover tooltip so rows stay dense and scannable.
import { MoreHorizontal, Users } from "lucide-react";
import type { HTMLAttributes, MouseEvent } from "react";
import { WorkTitleEditor } from "../../lib/WorkTitleEditor";
import { listTimeTitle } from "../../lib/listTime";
import { Dot } from "../../ui/Dot";
import type { Status } from "../../ui/Status";
import type { ConversationDot, ConversationRow as RowModel } from "./model";
import styles from "./ConversationRow.module.css";

const DOT_STATUS: Record<Exclude<ConversationDot, "none">, Status> = { wait: "wait", failed: "bad", busy: "doing" };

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
  onRename: (row: RowModel, title: string) => Promise<void>;
  onEndRename: () => void;
};

export function ConversationRow({ row, selected, editing, dragging, dropMark, gesture, onNudge, onMenu, onRename, onEndRename }: ConversationRowProps) {
  const cls = [styles.row, selected ? styles.selected : "", dragging ? styles.dragging : "", dropMark ? styles[dropMark] : ""].filter(Boolean).join(" ");
  const metaParts: string[] = [row.title];
  if (row.dotWord) metaParts.push(row.dotWord);
  if (row.kind === "team") metaParts.push("团队");
  if (row.pinned && row.projectName) metaParts.push(row.projectName);
  if (row.modelLabel) metaParts.push(row.modelLabel);
  const tooltip = metaParts.join(" · ");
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
        <WorkTitleEditor placement="list" label="对话名称" title={row.titleTarget} onSave={(title) => onRename(row, title)} onClose={onEndRename} />
      ) : (
        <>
          <a className={styles.open} href={row.route} draggable={false} aria-current={selected ? "page" : undefined} title={tooltip}>
            <span className={styles.lead}>
              {row.dot !== "none" ? (
                <Dot status={DOT_STATUS[row.dot]} label={row.dotWord} />
              ) : row.kind === "team" ? (
                <Users size={12} className={styles.teamIcon} aria-label="团队对话" />
              ) : (
                <span className={styles.idleDot} aria-hidden="true" />
              )}
            </span>
            <span className={styles.title}>{row.title}</span>
            <span className={styles.mark}>
              <time className={styles.time} dateTime={row.activityAt} title={listTimeTitle(row.activityAt)}>{row.timeText}</time>
            </span>
          </a>
          <button type="button" className={styles.more} onClick={more} aria-label={`更多：${row.title}`} aria-haspopup="menu">
            <MoreHorizontal size={15} aria-hidden="true" />
          </button>
        </>
      )}
    </div>
  );
}
