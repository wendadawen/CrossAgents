// Primary pane layout hooks and session/dock actions (persisted in localStorage `crossagents.panes`).

import { useSyncExternalStore } from "react";
import { dockOf, moveTab, showTab } from "../lib/docks.ts";
import { PANE_KINDS } from "./paneKinds.ts";
import { paneStore } from "./paneStore.ts";
import type { PaneKind, Target } from "./paneTypes.ts";

/** A conversation was clicked: the tabs follow it. */
export function focusSession(name: string) {
  const focus = paneStore.getFocus();
  if (focus === name) return;
  // The first click since the page loaded moves nothing: the tabs already show this one.
  if (!focus) {
    paneStore.setFocus(name);
    paneStore.changed();
    return;
  }
  paneStore.sessionTargets.set(focus, paneStore.getTarget());
  paneStore.setFocus(name);
  paneStore.setTarget(paneStore.sessionTargets.get(name) ?? null);
  paneStore.changed();
}

/** Shows `kind` wherever its tab is (on the right if it has none), for `what`. */
export function openTool(kind: PaneKind, what?: Target) {
  paneStore.setTarget(what ?? paneStore.getTarget());
  paneStore.setFloatTab(kind);
  paneStore.setPeek(true);
  paneStore.setDocks(showTab(paneStore.getState().docks, kind));
}

/** Shows the tab the route opened, without unfolding the right dock for good. */
export function routeTool(kind: PaneKind) {
  paneStore.setFloatTab(kind);
  paneStore.setDocks(showTab(paneStore.getState().docks, kind, false));
}

/** The right dock's switch. Empty, it starts again with a closed tab, or the bottom dock's first. */
export function toggleTools() {
  const docks = paneStore.getState().docks;
  const { right, bottom } = docks;
  if (right.open) return closeTools();
  if (right.tabs.length) return paneStore.setDocks({ ...docks, right: { ...right, open: true } });
  const closed = PANE_KINDS.find((p) => !dockOf(docks, p.kind))?.kind ?? bottom.tabs[0];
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
