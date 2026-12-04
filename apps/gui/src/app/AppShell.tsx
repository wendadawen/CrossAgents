// The app's frame: a list column, the main area and a panel.
// How the three sit together at each width is written once, in styles/frame.css, by container
// queries on this element; this file only knows what needs JS — the back stack of the narrow
// layout (list → page → panel), Esc and the scrim of the covering panel, the swipe back.
import { useEffect, useRef, type ReactNode } from "react";
import { usePlatform, registerShellRoot } from "../platform";
import { dismissTopOverlay } from "../lib/backStack";
import { useBackHandler } from "../lib/useBackHandler";
import type { RouteDirection } from "../lib/routes";
import { useSwipeBack } from "./useSwipeBack";
import { useColumnResize } from "./useColumnResize";
import { ConnectionBanner, UpdateBanner } from "./BannersPage";
import { ResizeBar } from "../ui/ResizeBar";
import styles from "./AppShell.module.css";

export type AppShellProps = {
  /** Narrow layout only: which page is on screen. The list is the root page. */
  screen: "list" | "main";
  /** The list column is folded away (Ctrl+B). Ignored on the narrow layout, where the list is a page. */
  listHidden: boolean;
  panelOpen: boolean;
  onClosePanel: () => void;
  /** Old master–detail pages key off this (see app/routes.ts showsDetail). */
  detail: boolean;
  /** How the route just changed and how many times it has; drives the push / pop motion. */
  direction: RouteDirection;
  transitionKey: number;
  /** Identifies the main page, so the swipe gesture starts from rest on every new one. */
  pageKey: string;
  /** Narrow only: leave the main page (swipe back). */
  onBack: () => void;
  banners?: ReactNode;
  hostRail?: ReactNode;
  list: ReactNode;
  main: ReactNode;
  panel?: ReactNode;
  /** Hosts that live beside the frame (file viewer, drag layer…). */
  children?: ReactNode;
};

export function AppShell(p: AppShellProps) {
  const { layout } = usePlatform();
  const narrow = layout === "narrow";
  const wide = layout === "wide";
  const desktop = !narrow;
  const covering = !wide && p.panelOpen;
  const panelRef = useRef<HTMLElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const resize = useColumnResize(frameRef, desktop);

  // The covering panel (medium) and the panel page (narrow): Esc and the system Back close it.
  useEffect(() => {
    if (!covering) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      // The topmost overlay goes first (a menu over the panel); the panel is the last one.
      if (dismissTopOverlay()) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [covering]);
  useBackHandler(covering, p.onClosePanel);
  // Focus stays in the panel while it covers the conversation.
  useEffect(() => {
    const panel = panelRef.current;
    if (covering && panel && !panel.contains(document.activeElement)) panel.focus({ preventScroll: true });
  }, [covering]);

  const swipe = useSwipeBack({ enabled: narrow && p.screen === "main" && !p.panelOpen, resetKey: p.pageKey, onBack: p.onBack });
  const motion = p.transitionKey > 0 && narrow ? (p.direction === "push" ? styles.push : p.direction === "pop" ? styles.pop : p.direction === "tab" ? styles.tab : "") : "";

  return (
    <div className={`ca-shell frame-host ${p.detail ? "ca-is-detail" : ""}`} ref={registerShellRoot}>
      {p.banners ?? (
        <>
          <ConnectionBanner />
          <UpdateBanner />
        </>
      )}
      <div className="frame-body">
        {desktop && p.hostRail ? <div className="frame-rail">{p.hostRail}</div> : null}
        <div
          ref={frameRef}
          className={`frame ${p.listHidden ? "ca-chats-collapsed" : ""} ${p.panelOpen && wide ? "with-drawer" : ""}`.trim()}
          data-screen={p.screen}
          data-list={p.listHidden ? "hidden" : "shown"}
          data-panel={p.panelOpen ? "open" : "closed"}
        >
          <div
            key="list"
            className={`frame-list ${narrow && p.direction === "pop" && p.transitionKey > 0 ? styles.pop : ""}`.trim()}
          >
            {p.list}
          </div>
          {desktop && !p.listHidden && (
            <ResizeBar className="frame-resize frame-resize-list" onPointerDown={resize.onPointerDown("sidebar")} onDoubleClick={resize.onDoubleClick("sidebar")} />
          )}
          <div key={p.pageKey} ref={swipe.ref} className={`frame-main ${motion}`.trim()} {...swipe.handlers}>
            {p.main}
          </div>
          <div className="frame-scrim" onClick={p.onClosePanel} aria-hidden="true" />
          {p.panel ? (
            <aside className="frame-panel" ref={panelRef} tabIndex={-1} aria-label="面板">
              {p.panel}
            </aside>
          ) : null}
          {desktop && p.panel && p.panelOpen && (
            <ResizeBar className="frame-resize frame-resize-panel" onPointerDown={resize.onPointerDown("panel")} onDoubleClick={resize.onDoubleClick("panel")} />
          )}
        </div>
      </div>
      {p.children}
    </div>
  );
}
