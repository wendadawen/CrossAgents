import { useCallback, useEffect, useRef, useState } from "react";
import { useBackHandler } from "../../lib/useBackHandler";
import { focusSession, openTool, useLayout } from "../../panes";
import { usePlatform } from "../../platform";
import { RAIL_ROOM, SIDE_ROOM, useRail } from "../../rail";
import { useSidebar } from "../../sidebarState";

/** Pane measurement, rail vs drawer responsiveness, and keyboard/back dismissal for SessionPage. */
export function useSessionShell(name: string, hasSide: boolean) {
  const { hidden: railOff } = useRail();
  const [drawer, setDrawer] = useState(false);
  const [width, setWidth] = useState(0);
  const paneRef = useRef<HTMLElement | null>(null);
  const ro = useRef<ResizeObserver | null>(null);
  const measure = useCallback((el: HTMLElement | null) => {
    paneRef.current = el;
    ro.current?.disconnect();
    if (!el) return;
    setWidth(el.clientWidth);
    ro.current = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.current.observe(el);
  }, []);

  const sidebar = useSidebar();
  const platform = usePlatform();
  const narrow = platform.layout === "narrow";
  const floatTools = platform.layout !== "wide";
  const { state: panesState } = useLayout();
  const toolsOpen = panesState.docks.right.open && !floatTools;
  const rail = !railOff && !toolsOpen && width >= (hasSide ? SIDE_ROOM : RAIL_ROOM);

  useEffect(() => {
    if (rail) setDrawer(false);
  }, [rail]);

  const drawerRef = useRef<HTMLElement | null>(null);
  const drawerOpen = !rail && hasSide && drawer;
  useBackHandler(drawerOpen, () => setDrawer(false));
  useEffect(() => {
    if (!drawer) return;
    drawerRef.current?.focus();
    const close = () => setDrawer(false);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("hashchange", close);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("hashchange", close);
    };
  }, [drawer]);

  return {
    paneRef,
    drawerRef,
    measure,
    rail,
    drawer,
    toggleDrawer: () => setDrawer((d) => !d),
    closeDrawer: () => setDrawer(false),
    canShowRail: railOff && !toolsOpen && width >= (hasSide ? SIDE_ROOM : RAIL_ROOM),
    narrow,
    sidebarDocked: sidebar.docked,
    focusPane: () => focusSession(name),
    openGraph: () => openTool("graph", { agent: name }),
    focusComposer: () => paneRef.current?.querySelector<HTMLTextAreaElement>(".dock .composer textarea")?.focus(),
  };
}
