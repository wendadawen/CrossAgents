// The team notes, one row each; a row opens in place to the whole note, rendered as Markdown.
import { ChevronRight } from "lucide-react";
import { Prose } from "../../components";
import { Tooltip } from "../../ui/Tooltip";
import type { NoteRow } from "./model";
import styles from "./NoteList.module.css";

export type NoteListProps = {
  rows: NoteRow[];
  /** Keys of the notes shown in full. */
  open: ReadonlySet<string>;
  onToggle: (key: string) => void;
};

export function NoteList({ rows, open, onToggle }: NoteListProps) {
  if (rows.length === 0) {
    return (
      <p className={styles.empty} title="agent 用 note_write 写的团队笔记会出现在这里">
        还没有团队笔记
      </p>
    );
  }
  return (
    <ul className={styles.list}>
      {rows.map((row) => {
        const isOpen = open.has(row.key);
        return (
          <li key={row.key} className={styles.item}>
            <button type="button" className={styles.head} aria-expanded={isOpen} onClick={() => onToggle(row.key)}>
              <ChevronRight size={16} strokeWidth={1.75} className={isOpen ? `${styles.chev} ${styles.chevOpen}` : styles.chev} aria-hidden="true" />
              <span className={styles.key}>{row.key}</span>
              <Tooltip text={row.whenFull}>
                <span className={styles.when}>{row.when}</span>
              </Tooltip>
              <span className={styles.sub}>
                <span className={styles.author}>{row.author}</span>
                {!isOpen && row.preview && <span className={styles.preview}>{row.preview}</span>}
              </span>
            </button>
            {isOpen && (
              <div className={styles.body}>
                <Prose text={row.text} doc />
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}
