import type { ReactNode, RefObject } from "react";
import { PanelRightClose } from "lucide-react";
import { toggleRail } from "../../shell/rail";
import { Icon } from "../../ui";
import { ResizeBar } from "../../ui/ResizeBar";
import { useRailWidth } from "./useRailWidth";
import styles from "./Session.module.css";
import "../../views/Rail.module.css";

/** Side rail for team/work sessions (docked beside conversation on wide viewports, or modal drawer on narrow). */
export function SessionRail({
  paneRef,
  drawerRef,
  rail,
  drawer,
  side,
  sideLabel,
  onCloseDrawer,
}: {
  paneRef: RefObject<HTMLElement | null>;
  drawerRef: RefObject<HTMLElement | null>;
  rail: boolean;
  drawer: boolean;
  side?: ReactNode;
  sideLabel: string;
  onCloseDrawer: () => void;
}) {
  const railResize = useRailWidth(paneRef, Boolean(side) && rail);
  if (!side) return null;
  return (
    <>
      {rail && (
        <aside className={`rail rail-run ${styles.railShell}`.trim()} aria-label={sideLabel}>
          <ResizeBar onPointerDown={railResize.onPointerDown} onDoubleClick={railResize.onDoubleClick} />
          <div className={styles.railHeader}>
            <span className={styles.railHeaderTitle}>{sideLabel}</span>
            <button
              type="button"
              className="v3-ib sm"
              onClick={toggleRail}
              title="收起右侧栏"
              aria-label="收起右侧栏"
            >
              <PanelRightClose size={14} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" />
            </button>
          </div>
          <div className={styles.railScroll}>{side}</div>
        </aside>
      )}
      {!rail && drawer && (
        <>
          <div className="rail-scrim" onClick={onCloseDrawer} />
          <aside className="rail rail-run rail-drawer" role="dialog" aria-label={sideLabel} ref={drawerRef} tabIndex={-1}>
            <div className="rail-drawer-head">
              <strong>{sideLabel}</strong>
              <span className="spacer" />
              <button type="button" className="ghost icon" onClick={onCloseDrawer} aria-label="关闭面板" title="关闭面板">
                <Icon name="close" size={14} />
              </button>
            </div>
            <div className={styles.railScroll}>{side}</div>
          </aside>
        </>
      )}
    </>
  );
}
