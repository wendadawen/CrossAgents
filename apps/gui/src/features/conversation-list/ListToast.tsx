// A one-line notice over the foot of the list: what a move or an archive did, with 撤销 when it can be undone.
import styles from "./ListToast.module.css";

export type ListToastProps = { text: string; onUndo?: () => void };

export function ListToast({ text, onUndo }: ListToastProps) {
  return (
    <div className={styles.toast} role="status">
      <span className={styles.text}>{text}</span>
      {onUndo && (
        <button type="button" className={styles.undo} onClick={onUndo}>
          撤销
        </button>
      )}
    </div>
  );
}
