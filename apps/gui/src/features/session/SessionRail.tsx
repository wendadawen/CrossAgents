import type { ReactNode, RefObject } from "react";
import { PanelRightClose } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { toggleRail } from "../../rail";
import { Icon } from "../../ui";
import { ResizeBar } from "../../ui/ResizeBar";
import { SingleSessionInspector } from "./SingleSessionInspector";
import { useRailWidth } from "./useRailWidth";
import styles from "./Session.module.css";

/** Side rail (docked beside conversation on wide viewports, or modal drawer on narrow). */
export function SessionRail({
  paneRef,
  drawerRef,
  rail,
  drawer,
  side,
  sideLabel,
  onCloseDrawer,
  agent,
  plugins,
  turns,
  tasks,
  led,
  everyone,
}: {
  paneRef: RefObject<HTMLElement | null>;
  drawerRef: RefObject<HTMLElement | null>;
  rail: boolean;
  drawer: boolean;
  side?: ReactNode;
  sideLabel: string;
  onCloseDrawer: () => void;
  agent: Agent;
  plugins?: PluginInfo[];
  turns: TranscriptTurn[];
  tasks: { run: RunDetail["run"]; task: Task }[];
  led: RunDetail[];
  everyone: Agent[];
}) {
  const railResize = useRailWidth(paneRef, rail);
  return (
    <>
      {rail && (
        <aside className={`rail ${side ? "rail-run" : ""} ${styles.railShell}`.trim()} aria-label={side ? sideLabel : "对话详情"}>
          <ResizeBar onPointerDown={railResize.onPointerDown} onDoubleClick={railResize.onDoubleClick} />
          <div className={styles.railHeader}>
            <span className={styles.railHeaderTitle}>{side ? sideLabel : "对话详情"}</span>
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
          <div className={styles.railScroll}>
            {side ?? (
              <SingleSessionInspector
                agent={agent}
                plugins={plugins}
                turns={turns}
                tasks={tasks}
                led={led}
                everyone={everyone}
              />
            )}
          </div>
        </aside>
      )}
      {!rail && side && drawer && (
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
