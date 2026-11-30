import type { PointerEvent as ReactPointerEvent } from "react";
import styles from "./ResizeBar.module.css";

/** The grip on a column's left edge: drag to resize, double click to put the width back. */
export function ResizeBar({ onPointerDown, onDoubleClick }: { onPointerDown: (e: ReactPointerEvent<HTMLElement>) => void; onDoubleClick: () => void }) {
  return <div className={styles.bar} role="separator" aria-orientation="vertical" title="拖动调整宽度，双击还原" onPointerDown={onPointerDown} onDoubleClick={onDoubleClick} />;
}
