import type { PointerEvent as ReactPointerEvent } from "react";
import styles from "./ResizeBar.module.css";

/** A drag bar on a column or dock edge: drag to resize, double click to restore. */
export function ResizeBar({
  className,
  orientation = "vertical",
  title,
  onPointerDown,
  onDoubleClick,
}: {
  className?: string;
  orientation?: "vertical" | "horizontal";
  title?: string;
  onPointerDown: (e: ReactPointerEvent<HTMLElement>) => void;
  onDoubleClick: () => void;
}) {
  return (
    <div
      className={className ?? styles.bar}
      role="separator"
      aria-orientation={orientation}
      title={title ?? (orientation === "horizontal" ? "拖动调整高度，双击还原，拖到底收起" : "拖动调整宽度，双击还原")}
      onPointerDown={onPointerDown}
      onDoubleClick={onDoubleClick}
    />
  );
}
