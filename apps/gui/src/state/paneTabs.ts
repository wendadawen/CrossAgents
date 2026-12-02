// Dock tab placement, selection, drag-drop, and closing operations.

import { closeTab, dockOf, moveTab, showTab, type DockId } from "../lib/docks.ts";
import { paneStore } from "./paneStore.ts";
import { isWebTab, type TabId } from "./paneTypes.ts";

/** Shows `tab` where it is, and asks for the drawer when docking does not fit. */
export function peekTab(tab: TabId) {
  paneStore.setFloatTab(tab);
  paneStore.setPeek(true);
  paneStore.setDocks(showTab(paneStore.getState().docks, tab));
}

/** Puts a new tab in `dock`. `show`: it comes to the front; else it just joins the row. */
export function placeTab(tab: TabId, dock: DockId, show = true) {
  const docks = paneStore.getState().docks;
  if (show) {
    paneStore.setFloatTab(tab);
    paneStore.setPeek(true);
    return paneStore.setDocks(moveTab(docks, tab, dock));
  }
  const { tabs, active, open } = docks[dock];
  paneStore.setDocks({ ...docks, [dock]: { tabs: [...tabs, tab], active: active ?? tab, open: open || tabs.length === 0 } });
}

export function pickTab(dock: DockId, tab: TabId) {
  const docks = paneStore.getState().docks;
  paneStore.setFloatTab(tab);
  paneStore.setDocks({ ...docks, [dock]: { ...docks[dock], active: tab } });
}

/**
 * Unfolds the dock `tab` is in and shows it there, so a tab opened from outside (an agent's
 * browser_open) is on screen rather than only built. A tab in no dock is left alone.
 */
export function showDockOf(tab: TabId) {
  const docks = paneStore.getState().docks;
  const dock = dockOf(docks, tab);
  if (!dock) return;
  const current = docks[dock];
  if (!current.tabs.includes(tab) || (current.open && current.active === tab)) return;
  paneStore.setDocks({ ...docks, [dock]: { ...current, active: tab, open: true } });
}

export const dropTab = (tab: TabId, dock: DockId, index?: number) =>
  paneStore.setDocks(moveTab(paneStore.getState().docks, tab, dock, index));

export function shutTab(tab: TabId) {
  if (paneStore.getFloatTab() === tab) paneStore.setFloatTab(null);
  const state = paneStore.getState();
  if (!isWebTab(tab)) return paneStore.setDocks(closeTab(state.docks, tab));
  // A browser page goes with its tab: a reload does not bring back one that was closed.
  const web = { ...state.web };
  delete web[tab];
  paneStore.setState({ ...state, docks: closeTab(state.docks, tab), web });
}
