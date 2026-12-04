// A dock's row of tabs, and dragging them: to reorder, or to the other dock. Pointer events rather
// than HTML5 drag and drop, which would hide the drop zones behind a system cursor and stop at a
// terminal's canvas. Where a tab lands is lib/docks.ts `dropTarget`. In the floating drawer tabs
// do not drag: there is nowhere else to put them.

import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type PointerEvent as ReactPointerEvent } from "react";
import { Icon } from "../ui";
import { Menu, type MenuItem } from "../ui/Menu";
import { browserAvailable, closeBrowserTab, newBrowserTab, useBrowserLabel } from "./browserDock";
import { sameBrowserOwner, type BrowserOwner } from "../lib/browserTabs";
import { viewerOwnerNow } from "../state/paneStore";
import type { DockId } from "../lib/docks";
import { dropTarget, type Drop, type Rect, type Strip } from "../lib/dockDrop";
import { closedKinds, paneLabel } from "../state/paneKinds";
import { dropTab, pickTab, shutTab } from "../state/paneTabs";
import { isTermTab, isWebTab, type TabId } from "../state/paneTypes";
import { openTool, useLayout } from "../state/panes";
import { closeTerminal, newTerminal, terminalsAvailable, useTabLabel, useTerminalScope } from "./terminal";
import tc from "./ToolColumn.module.css";

/** Pixels a pointer moves before a press on a tab becomes a drag. */
const DRAG_FROM = 5;

type Drag = { tab: TabId; owner: BrowserOwner | null; x: number; y: number; drop: Drop | null };
let drag: Drag | null = null;
const listeners = new Set<() => void>();
const setDrag = (next: Drag | null) => {
  drag = next;
  listeners.forEach((l) => l());
};
function subscribeDrag(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function getDragSnapshot() {
  return drag;
}
const useDrag = () => useSyncExternalStore(subscribeDrag, getDragSnapshot);

const rectOf = (el: Element | null): Rect | null => {
  if (!el) return null;
  const { left, top, right, bottom } = el.getBoundingClientRect();
  return { left, top, right, bottom };
};

/** What is on screen now, for `dropTarget`. */
function measure(x: number, y: number, tab: TabId): Drop | null {
  const center = rectOf(document.querySelector(".ca-main-col > .main"));
  if (!center) return null;
  const strips: Strip[] = [...document.querySelectorAll<HTMLElement>("[data-tabstrip]")].map((el) => ({
    dock: el.dataset.tabstrip as DockId,
    rect: rectOf(el)!,
    tabs: [...el.querySelectorAll<HTMLElement>("[data-tab]")].map((t) => {
      const r = t.getBoundingClientRect();
      return { id: t.dataset.tab!, left: r.left, right: r.right };
    }),
  }));
  return dropTarget(x, y, tab, { strips, center, right: rectOf(document.querySelector("[data-tabdock=right]")), bottom: rectOf(document.querySelector("[data-tabdock=bottom]")) });
}

/** Press on a tab: past DRAG_FROM it is a drag, and letting go drops it; Escape calls it off. */
function startDrag(e: ReactPointerEvent, tab: TabId, viewer: BrowserOwner | null, onDragged: () => void) {
  if (e.button !== 0) return;
  const x0 = e.clientX;
  const y0 = e.clientY;
  let moving = false;
  const move = (ev: PointerEvent) => {
    if (!moving && Math.hypot(ev.clientX - x0, ev.clientY - y0) < DRAG_FROM) return;
    if (!moving) {
      moving = true;
      onDragged();
      document.body.classList.add("tab-dragging");
    }
    setDrag({ tab, owner: viewer, x: ev.clientX, y: ev.clientY, drop: measure(ev.clientX, ev.clientY, tab) });
  };
  const finish = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", finish);
    window.removeEventListener("keydown", key, true);
    document.body.classList.remove("tab-dragging");
    setDrag(null);
  };
  const up = () => {
    const drop = drag?.drop;
    finish();
    if (drop && canAct(tab, viewer)) dropTab(tab, drop.dock, drop.index);
  };
  const key = (ev: KeyboardEvent) => {
    if (ev.key !== "Escape") return;
    ev.stopPropagation();
    finish();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", finish);
  window.addEventListener("keydown", key, true);
}

/** What a tab is called. */
function useLabel() {
  const termLabel = useTabLabel();
  const webLabel = useBrowserLabel();
  return (tab: TabId) => (isTermTab(tab) ? termLabel(tab) : isWebTab(tab) ? webLabel(tab) : paneLabel(tab));
}

function canAct(tab: TabId, viewer: BrowserOwner | null) {
  return !isWebTab(tab) || sameBrowserOwner(viewer, viewerOwnerNow());
}

export function TabRow({ dock, viewer, tabs, active, narrow }: { dock: DockId; viewer: BrowserOwner | null; tabs: TabId[]; active: TabId | null; narrow: boolean }) {
  const dragging = useDrag();
  const label = useLabel();
  const row = useRef<HTMLDivElement>(null);
  // A drag ends in a click on whatever it let go over: that click is not a pick.
  const dragged = useRef(false);
  // A page's title arrives after its tab does and widens it; the active tab keeps the row scrolled
  // to it then too, not only when it changed.
  const activeName = active ? label(active) : "";
  // The row scrolls sideways; with more tabs than fit, the active one can end up out of sight
  // (the right dock's own tabs fill it before a browser tab opens). Bring it back on a change.
  useEffect(() => {
    const strip = row.current;
    if (!strip || !active) return;
    const el = [...strip.querySelectorAll<HTMLElement>("[data-tab]")].find((t) => t.dataset.tab === active);
    el?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }, [active, activeName, tabs.length]);
  const shut = (tab: TabId) => {
    if (!canAct(tab, viewer)) return;
    if (isTermTab(tab)) return closeTerminal(tab);
    if (isWebTab(tab)) return closeBrowserTab(tab);
    shutTab(tab);
  };
  return (
    <div className={tc.tabRow} role="tablist" data-tabstrip={narrow ? undefined : dock} ref={row}>
      {tabs.map((tab) => (
        <div
          key={tab}
          data-tab={tab}
          className={`${tc.dockTab} ${tab === active ? tc.active : ""} ${dragging?.tab === tab ? tc.dragged : ""}`}
          onPointerDown={(e) => {
            dragged.current = false;
            if (tab !== "team" && !narrow && !(e.target as Element).closest(`.${tc.dockTabX}`)) startDrag(e, tab, viewer, () => (dragged.current = true));
          }}
          onAuxClick={(e) => {
            if (tab !== "team" && e.button === 1) shut(tab);
          }}
        >
          <button
            type="button"
            role="tab"
            className={tc.dockTabPick}
            aria-selected={tab === active}
            onClick={() => {
              if (!dragged.current && canAct(tab, viewer)) pickTab(dock, tab);
            }}
          >
            {isTermTab(tab) && <Icon name="terminal" size={13} />}
            {isWebTab(tab) && <Icon name="globe" size={13} />}
            {label(tab)}
          </button>
          {tab !== "team" && <button type="button" className={tc.dockTabX} onClick={() => shut(tab)} title={`关闭${label(tab)}`} aria-label={`关闭${label(tab)}`}>
            <Icon name="close" size={12} />
          </button>}
        </div>
      ))}
      <AddTab dock={dock} viewer={viewer} />
    </div>
  );
}

/** + : a new terminal, a new browser tab, and what has no tab now. */
function AddTab({ dock, viewer }: { dock: DockId; viewer: BrowserOwner | null }) {
  const { state } = useLayout();
  const [open, setOpen] = useState(false);
  const btnRef = useRef<HTMLButtonElement>(null);
  const closed = closedKinds(state.docks);
  const scope = useTerminalScope();
  const canTerminal = terminalsAvailable() && !!scope;
  const canBrowser = browserAvailable();
  const items: MenuItem[] = [
    {
      key: "browser",
      icon: <Icon name="globe" size={14} />,
      label: "新建浏览器标签",
      disabledReason: !canBrowser ? "这个窗口没有内置浏览器" : !viewer ? "请先打开对话" : undefined,
      disabled: !canBrowser || !viewer,
      onSelect: () => { if (sameBrowserOwner(viewer, viewerOwnerNow())) newBrowserTab(dock); },
    },
    ...(canTerminal
      ? [{ key: "terminal", icon: <Icon name="terminal" size={14} />, label: "新建终端", onSelect: () => void newTerminal(dock) } satisfies MenuItem]
      : []),
    ...closed.map(
      (p): MenuItem => ({
        key: p.kind,
        label: p.label,
        onSelect: () => {
          dropTab(p.kind, dock);
          openTool(p.kind);
        },
      }),
    ),
  ];
  return (
    <div className={tc.dockAdd}>
      <button
        ref={btnRef}
        type="button"
        className="ghost icon"
        title="打开标签"
        aria-label="打开标签"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <Icon name="plus" size={15} />
      </button>
      {open && (
        <Menu
          anchorRef={btnRef}
          items={items}
          onClose={() => setOpen(false)}
          align="start"
          prefer={dock === "bottom" ? "above" : "below"}
          label="打开标签"
        />
      )}
    </div>
  );
}

/** While a tab is dragged: where it would land, and the tab under the pointer. */
export function TabDragLayer() {
  const d = useDrag();
  const { viewer } = useLayout();
  const label = useLabel();
  const zoneRef = useRef<HTMLDivElement>(null);
  const markerRef = useRef<HTMLDivElement>(null);
  const ghostRef = useRef<HTMLDivElement>(null);

  const zone = d?.drop?.zone;
  const marker = d?.drop?.marker;

  useLayoutEffect(() => {
    if (!d) return;
    if (ghostRef.current) {
      ghostRef.current.style.left = `${d.x}px`;
      ghostRef.current.style.top = `${d.y}px`;
    }
    if (zone && marker === undefined && zoneRef.current) {
      zoneRef.current.style.left = `${zone.left}px`;
      zoneRef.current.style.top = `${zone.top}px`;
      zoneRef.current.style.width = `${zone.right - zone.left}px`;
      zoneRef.current.style.height = `${zone.bottom - zone.top}px`;
    }
    if (zone && marker !== undefined && markerRef.current) {
      markerRef.current.style.left = `${marker - 1}px`;
      markerRef.current.style.top = `${zone.top + 6}px`;
      markerRef.current.style.height = `${zone.bottom - zone.top - 12}px`;
    }
  }, [d, zone, marker]);

  if (!d || (isWebTab(d.tab) && !sameBrowserOwner(d.owner, viewer))) return null;
  return (
    <>
      {zone && marker === undefined && <div className={tc.dropZone} ref={zoneRef} />}
      {zone && marker !== undefined && <div className={tc.dropMarker} ref={markerRef} />}
      <div className={tc.tabGhost} ref={ghostRef}>
        {label(d.tab)}
      </div>
    </>
  );
}
