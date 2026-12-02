import { useEffect, useRef } from "react";
import { BOTTOM, COLLAPSE, cancelBottomDrag, dragBottom, setBottomHeight, useBottomHeight } from "../lib/widths";
import { ToolColumn } from "../shell/ToolColumn";
import { closeBottom } from "../state/panes";
import { ResizeBar } from "../ui/ResizeBar";
import type { DockTools } from "./useAppRouteState";

/** Resizable bottom tool dock for wide screens. */
export function BottomDock({ tools }: { tools: DockTools }) {
  const bottomHeight = useBottomHeight();
  const dockRef = useRef<HTMLElement>(null);

  useEffect(() => () => cancelBottomDrag(), []);

  useEffect(() => {
    dockRef.current?.style.setProperty("--bottom-height", `${bottomHeight}px`);
  }, [bottomHeight]);

  return (
    <>
      <ResizeBar
        className="row-edge"
        orientation="horizontal"
        title="拖动调整高度，双击还原，拖到底收起"
        onPointerDown={(e) => dragBottom(e, bottomHeight, { below: COLLAPSE.bottom, close: closeBottom, hint: "collapse-bottom" })}
        onDoubleClick={() => setBottomHeight(BOTTOM.initial)}
      />
      <section ref={dockRef} className="bottom-dock">
        <ToolColumn dock="bottom" {...tools} />
      </section>
    </>
  );
}
