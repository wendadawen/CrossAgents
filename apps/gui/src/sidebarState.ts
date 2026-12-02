// The sidebar: docked unless hidden (remembered per browser). In a small window it has no
// column: it floats over the page while the pointer is on its button or on it (like Claude's
// desktop app), or until something is picked once opened by a click or Ctrl+B.

import { useSyncExternalStore } from "react";
import { getLayout, useLayout } from "./platform/layout.ts";

const SIDEBAR_KEY = "crossagents.sidebarHidden";
/** Narrower than this, the sidebar floats over the page instead of taking a column. */
export const COMPACT = "(max-width: 759px)";
const listeners = new Set<() => void>();
let sidebar = {
  hidden: (() => {
    try {
      return localStorage.getItem(SIDEBAR_KEY) === "1";
    } catch {
      return false;
    }
  })(),
  /** Floating over the page (small windows only): for as long as it is hovered, or until put
   *  away; not remembered. */
  peek: false as false | "hover" | "pinned",
};

function setSidebar(next: typeof sidebar) {
  sidebar = next;
  try {
    localStorage.setItem(SIDEBAR_KEY, sidebar.hidden ? "1" : "0");
  } catch {
    // Not remembered; fine.
  }
  listeners.forEach((l) => l());
}

export function toggleSidebar() {
  if (getLayout() === "narrow") setSidebar({ ...sidebar, peek: sidebar.peek === "pinned" ? false : "pinned" });
  else setSidebar({ ...sidebar, hidden: !sidebar.hidden });
}

let leaving: ReturnType<typeof setTimeout> | undefined;

/** The pointer reached the sidebar button or the floating sidebar. */
export function hoverSidebar() {
  clearTimeout(leaving);
  if (!sidebar.peek && getLayout() === "narrow") setSidebar({ ...sidebar, peek: "hover" });
}

/** The pointer left them: a hovered sidebar goes away, after a moment to cross the gap. */
export function unhoverSidebar() {
  clearTimeout(leaving);
  leaving = setTimeout(() => sidebar.peek === "hover" && setSidebar({ ...sidebar, peek: false }), 250);
}

export function closeSidebarPeek() {
  if (sidebar.peek) setSidebar({ ...sidebar, peek: false });
}

function subscribeSidebar(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSidebarSnapshot() {
  return sidebar;
}

/** Where the sidebar is: `docked` in its column, `floating` over the page, or neither. */
export function useSidebar() {
  const state = useSyncExternalStore(subscribeSidebar, getSidebarSnapshot);
  const compact = useLayout() === "narrow";
  return { docked: !compact && !state.hidden, floating: compact && !!state.peek, pinned: compact && state.peek === "pinned" };
}

/** Whether the sidebar is out of sight. */
export const useSidebarHidden = () => {
  const { docked, floating } = useSidebar();
  return !docked && !floating;
};
