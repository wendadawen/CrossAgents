// The sidebar visibility state: docked unless hidden (remembered per browser).

import { useSyncExternalStore } from "react";
import { useLayout } from "../platform/layout.ts";

const SIDEBAR_KEY = "crossagents.sidebarHidden";
const listeners = new Set<() => void>();
let hidden = (() => {
  try {
    return localStorage.getItem(SIDEBAR_KEY) === "1";
  } catch {
    return false;
  }
})();

function setHidden(next: boolean) {
  hidden = next;
  try {
    localStorage.setItem(SIDEBAR_KEY, hidden ? "1" : "0");
  } catch {
    // Not remembered; fine.
  }
  listeners.forEach((l) => l());
}

export function toggleSidebar() {
  setHidden(!hidden);
}

function subscribeSidebar(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSidebarSnapshot() {
  return hidden;
}

/** Whether the sidebar column is currently docked on screen. */
export function useSidebar() {
  const isHidden = useSyncExternalStore(subscribeSidebar, getSidebarSnapshot);
  const compact = useLayout() === "narrow";
  return { docked: !compact && !isHidden };
}

/** Whether the sidebar is out of sight. */
export const useSidebarHidden = () => !useSidebar().docked;
