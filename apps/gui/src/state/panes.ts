// Primary pane layout hooks and session/dock actions (persisted in localStorage `crossagents.panes`).

import { useLayoutEffect, useSyncExternalStore } from "react";
import type { BrowserOwner, BrowserScope } from "../lib/browserTabs.ts";
import { dockOf, moveTab, showTab } from "../lib/docks.ts";
import { PANE_KINDS } from "./paneKinds.ts";
import { paneStore, setViewer } from "./paneStore.ts";
import type { PaneKind, TabId } from "./paneTypes.ts";

/** Shows `kind` wherever its tab is (on the right if it has none). */
export function openTool(kind: PaneKind) {
  paneStore.setFloatTab(kind);
  paneStore.setPeek(true);
  paneStore.setDocks(showTab(paneStore.getState().docks, kind));
}

/** Open the right dock with the tabs visible to the current route. */
export function openTools(rightTabs: readonly TabId[], bottomTabs: readonly TabId[]) {
  const docks = paneStore.getState().docks;
  if (rightTabs.length) {
    paneStore.setDocks({ ...docks, right: { ...docks.right, open: true } });
    return;
  }
  const next = PANE_KINDS.find((p) => p.kind !== "team" && !dockOf(docks, p.kind))?.kind ?? bottomTabs[0];
  if (next) paneStore.setDocks(moveTab(docks, next, "right"));
}

export function closeTools() {
  const docks = paneStore.getState().docks;
  paneStore.setPeek(false);
  paneStore.setDocks({ ...docks, right: { ...docks.right, open: false } });
}

export const closeBottom = () => {
  const docks = paneStore.getState().docks;
  paneStore.setDocks({ ...docks, bottom: { ...docks.bottom, open: false } });
};

const getLayoutSnapshot = () => paneStore.getView();

export const useLayout = () => useSyncExternalStore(paneStore.subscribe, getLayoutSnapshot);


/** The app route owns the viewer even while both tool docks are folded. */
export function useToolViewer(scope: BrowserScope, agentId: string | null): BrowserOwner | null {
  useLayoutEffect(() => {
    setViewer(agentId, scope);
    return () => setViewer(null, scope);
  }, [scope, agentId]);
  return agentId ? { scope, agentId } : null;
}
