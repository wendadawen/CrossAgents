import { useCallback, useEffect, useRef, useState } from "react";
import { useBackHandler } from "../../lib/useBackHandler";
import { closeTools, useLayout } from "../../state/panes";
import { usePlatform } from "../../platform";
import { SIDE_ROOM, setRailHidden, useRail } from "../../shell/rail";

/** Pane measurement, rail vs drawer responsiveness, and keyboard/back dismissal for SessionPage. */
export function useSessionShell(hasSide: boolean, requested: boolean, onDismissRequest?: () => void) {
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

  const platform = usePlatform();
  const narrow = platform.layout === "narrow";
  const floatTools = platform.layout !== "wide";
  const { state: panesState, peek } = useLayout();
  const toolsOpen = panesState.docks.right.open || (floatTools && peek);
  const dockable = hasSide && !narrow && width >= SIDE_ROOM;
  const rail = dockable && !toolsOpen && (!railOff || requested);
  const drawerOpen = hasSide && !toolsOpen && !dockable && (drawer || requested);

  const dismissRequest = () => {
    if (requested) onDismissRequest?.();
  };
  const focusComposer = () => paneRef.current?.querySelector<HTMLTextAreaElement>(".dock .composer textarea")?.focus();
  const closeSide = () => {
    setDrawer(false);
    if (rail) setRailHidden(true);
    dismissRequest();
  };
  const toggleSide = () => {
    if (rail || drawerOpen) return closeSide();
    if (toolsOpen) closeTools();
    if (!narrow) setRailHidden(false);
    setDrawer(true);
  };

  useEffect(() => {
    if (!hasSide || toolsOpen) setDrawer(false);
  }, [hasSide, toolsOpen]);

  useEffect(() => {
    if (requested && !dockable && !toolsOpen) setDrawer(true);
  }, [requested, dockable, toolsOpen]);

  const drawerRef = useRef<HTMLElement | null>(null);
  const closeRef = useRef(closeSide);
  closeRef.current = closeSide;
  useBackHandler(drawerOpen, closeSide);
  useEffect(() => {
    if (!drawerOpen) return;
    const panel = drawerRef.current;
    if (panel && !panel.contains(document.activeElement)) panel.focus({ preventScroll: true });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) closeRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [drawerOpen]);

  return {
    paneRef,
    drawerRef,
    measure,
    hasSide,
    rail,
    drawer: drawerOpen,
    toggleSide,
    closeSide,
    dismissRequest,
    reply: () => {
      if (drawerOpen) closeSide();
      requestAnimationFrame(focusComposer);
    },
    narrow,
    focusComposer,
  };
}
