// Dock tab placement, selection, drag-drop, and closing operations.

import { closeTab, dockOf, moveTab, showTab, type DockId } from "../lib/docks.ts";
import { paneStore, viewerOwnerNow, ownsWeb } from "./paneStore.ts";
import { isWebTab, type TabId, type TermTab, type WebTab } from "./paneTypes.ts";

/** Shows `tab` where it is, and asks for the drawer when docking does not fit. */
export function peekTab(tab: Exclude<TabId, WebTab>) {
  paneStore.setFloatTab(tab);
  paneStore.setPeek(true);
  paneStore.setDocks(showTab(paneStore.getState().docks, tab));
}

/** Puts a new tab in `dock`. `show`: it comes to the front; else it just joins the row. */
export function placeTab(tab: TermTab, dock: DockId, show = true) {
  const docks = paneStore.getState().docks;
  if (show) {
    paneStore.setFloatTab(tab);
    paneStore.setPeek(true);
    return paneStore.setDocks(moveTab(docks, tab, dock));
  }
  const { tabs, active, open } = docks[dock];
  paneStore.setDocks({ ...docks, [dock]: { tabs: [...tabs, tab], active: active ?? tab, open: open || tabs.length === 0 } });
}

function canSelect(tab: TabId) {
  const owner = viewerOwnerNow();
  return !isWebTab(tab) || (!!owner && ownsWeb(tab, owner));
}

export function pickTab(dock: DockId, tab: TabId) {
  const docks = paneStore.getState().docks;
  if (!canSelect(tab)) return;
  const actual = dockOf(docks, tab);
  if (!actual) return;
  dock = actual;
  paneStore.setFloatTab(tab);
  paneStore.setDocks({ ...docks, [dock]: { ...docks[dock], active: tab } });
}

export const dropTab = (tab: TabId, dock: DockId, index?: number) => {
  if (tab !== "team" && canSelect(tab)) paneStore.setDocks(moveTab(paneStore.getState().docks, tab, dock, index));
};

export function shutTab(tab: Exclude<TabId, WebTab>) {
  if (tab === "team") return;
  if (paneStore.getFloatTab() === tab) paneStore.setFloatTab(null);
  return paneStore.setDocks(closeTab(paneStore.getState().docks, tab));
}
