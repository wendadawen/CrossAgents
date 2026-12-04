// Primary pane layout hooks and session/dock actions (persisted in localStorage `crossagents.panes`).

import { useLayoutEffect, useSyncExternalStore } from "react";
import type { BrowserOwner, BrowserScope } from "../lib/browserTabs.ts";
import { dockOf, moveTab, showTab } from "../lib/docks.ts";
import { PANE_KINDS } from "./paneKinds.ts";
import { paneStore, ownsWeb, setViewer, viewerOwnerNow } from "./paneStore.ts";
import { isWebTab, type PaneKind, type TabId } from "./paneTypes.ts";

/** Shows `kind` wherever its tab is (on the right if it has none). */
export function openTool(kind: PaneKind) {
  paneStore.setFloatTab(kind);
  paneStore.setPeek(true);
  paneStore.setDocks(showTab(paneStore.getState().docks, kind));
}

/** The right dock's switch. Empty, it starts again with a closed tab, or the bottom dock's first. */
export function toggleTools() {
  const docks = paneStore.getState().docks;
  const { right, bottom } = docks;
  if (right.open) return closeTools();
  const owner = viewerOwnerNow();
  const visible = (tab: TabId) => !isWebTab(tab) || (!!owner && ownsWeb(tab, owner));
  if (right.tabs.some(visible)) return paneStore.setDocks({ ...docks, right: { ...right, open: true } });
  const closed = PANE_KINDS.find((p) => !dockOf(docks, p.kind))?.kind ?? bottom.tabs.find(visible);
  if (closed) paneStore.setDocks(moveTab(docks, closed, "right"));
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
