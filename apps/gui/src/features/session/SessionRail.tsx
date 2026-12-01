import type { ReactNode, RefObject } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { Icon } from "../../components";
import { InfoRail } from "../../rail";
import { ResizeBar } from "../../ui/ResizeBar";
import { useRunSideResize } from "../../views/useRailResize";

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
  usage,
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
  usage: TranscriptUsage | null;
  turns: TranscriptTurn[];
  tasks: { run: RunDetail["run"]; task: Task }[];
  led: RunDetail[];
  everyone: Agent[];
}) {
  const sideResize = useRunSideResize(paneRef, rail && Boolean(side));
  return (
    <>
      {rail && side && (
        <aside className="rail rail-run" aria-label={sideLabel}>
          <ResizeBar onPointerDown={sideResize.onPointerDown} onDoubleClick={sideResize.onDoubleClick} />
          {side}
        </aside>
      )}
      {rail && !side && <InfoRail agent={agent} usage={usage} turns={turns} tasks={tasks} led={led} agents={everyone} />}
      {!rail && side && drawer && (
        <>
          <div className="rail-scrim" onClick={onCloseDrawer} />
          <aside className="rail rail-run rail-drawer" role="dialog" aria-label={sideLabel} ref={drawerRef} tabIndex={-1}>
            <div className="rail-drawer-head">
              <strong>{sideLabel}</strong>
              <span className="spacer" />
              <button className="ghost icon" onClick={onCloseDrawer} aria-label="关闭面板" title="关闭面板">
                <Icon name="close" size={14} />
              </button>
            </div>
            {side}
          </aside>
        </>
      )}
    </>
  );
}
