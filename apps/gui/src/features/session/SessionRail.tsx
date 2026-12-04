import type { ReactNode, RefObject } from "react";
import { PanelRightClose } from "lucide-react";
import { Icon } from "../../ui";
import { ResizeBar } from "../../ui/ResizeBar";
import { useRailWidth } from "./useRailWidth";
import styles from "./SessionRail.module.css";

/** One context panel, docked or presented as a drawer. */
export function SessionRail({
  paneRef,
  drawerRef,
  rail,
  drawer,
  side,
  sideLabel,
  onClose,
}: {
  paneRef: RefObject<HTMLElement | null>;
  drawerRef: RefObject<HTMLElement | null>;
  rail: boolean;
  drawer: boolean;
  side?: ReactNode;
  sideLabel: string;
  onClose: () => void;
}) {
  const resize = useRailWidth(paneRef, Boolean(side) && rail);
  if (!side || (!rail && !drawer)) return null;
  return (
    <>
      {drawer && <div className={styles.scrim} aria-hidden="true" onClick={onClose} />}
      <aside
        className={`rail ${styles.panel} ${drawer ? `rail-drawer ${styles.drawer}` : styles.docked}`}
        role={drawer ? "dialog" : undefined}
        aria-label={sideLabel}
        ref={drawerRef}
        tabIndex={drawer ? -1 : undefined}
      >
        {rail && <ResizeBar onPointerDown={resize.onPointerDown} onDoubleClick={resize.onDoubleClick} />}
        <div className={styles.header}>
          {rail && <span>{sideLabel}</span>}
          <button type="button" className="v3-ib sm" onClick={onClose} title="收起侧栏" aria-label="收起侧栏">
            {rail ? <PanelRightClose size={14} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" /> : <Icon name="close" size={14} />}
          </button>
        </div>
        <div className={styles.scroll}>{side}</div>
      </aside>
    </>
  );
}
