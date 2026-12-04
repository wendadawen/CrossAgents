// Reactive pane layout persistence, browser/viewer state.

import { closeTab, dockOf, moveTab, restoreDocks, shownTab, type DockId, type Docks } from "../lib/docks.ts";
import { getActiveHostScopeId, registerHostScoped, scopedStorageKey } from "../lib/hostScope.ts";
import { FRESH_TABS, isTab } from "./paneKinds.ts";
import { isWebTab, type TabId, type WebEntry, type WebTab } from "./paneTypes.ts";
import { sameBrowserOwner, type BrowserOwner, type BrowserScope } from "../lib/browserTabs.ts";

type Panes = { docks: Docks<TabId>; web: Record<string, WebEntry> };

const KEY = "crossagents.panes";
const listeners = new Set<() => void>();

/** The browser tabs a saved layout names, by tab; entries without a page or an owner are dropped. */
function readWeb(raw: unknown): Record<string, WebEntry> {
  const out: Record<string, WebEntry> = {};
  if (raw && typeof raw === "object") {
    for (const [tab, entry] of Object.entries(raw as Record<string, unknown>)) {
      const e = entry as { url?: unknown; owner?: unknown } | null;
      if (tab.startsWith("web:") && typeof e?.url === "string" && e.url && typeof e.owner === "string" && e.owner) {
        out[tab] = { url: e.url, owner: e.owner };
      }
    }
  }
  return out;
}

function load(): Panes {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(scopedStorageKey(KEY));
    const saved = JSON.parse(raw ?? "null");
    if (saved && typeof saved === "object") {
      const web = readWeb(saved.web);
      const docks = restoreDocks(saved, (tab): tab is TabId => isTab(tab) && (!isWebTab(tab) || !!web[tab]), FRESH_TABS);
      // The route-scoped team tab always belongs to the right tool column.
      if (docks.bottom.tabs.includes("team")) {
        const bottom = { ...docks.bottom, tabs: docks.bottom.tabs.filter((tab) => tab !== "team") };
        docks.bottom = { ...bottom, active: shownTab(bottom), open: bottom.open && bottom.tabs.length > 0 };
      }
      if (!docks.right.tabs.includes("team")) docks.right.tabs.unshift("team");
      const tabs = new Set([...docks.right.tabs, ...docks.bottom.tabs]);
      return { docks, web: Object.fromEntries(Object.entries(web).filter(([tab]) => tabs.has(tab as WebTab))) };
    }
  } catch {
    // Fall through to the default.
  }
  return { docks: restoreDocks(null, isTab, FRESH_TABS), web: {} };
}

let state: Panes = load();
let scope: BrowserScope = { hostId: getActiveHostScopeId() };
/**
 * In the floating drawer both docks are one row of tabs: the one showing, and whether something
 * opened on purpose asked for the drawer (its tab may be in the bottom dock, which floating hides).
 */
let floatTab: TabId | null = null;
let peek = false;
let viewer: BrowserOwner | null = null;
let view: { state: Panes; scope: BrowserScope; viewer: BrowserOwner | null; floatTab: TabId | null; peek: boolean } = {
  scope,
  viewer,
  state,
  floatTab,
  peek,
};

function changed() {
  view = { state, scope, viewer, floatTab, peek };
  listeners.forEach((l) => l());
}

function set(next: Panes) {
  state = next;
  try {
    if (typeof localStorage !== "undefined") {
      const { docks, ...rest } = state;
      localStorage.setItem(scopedStorageKey(KEY), JSON.stringify({ ...rest, ...docks }));
    }
  } catch {
    // The layout then lasts for this page only.
  }
  changed();
}

const setDocks = (docks: Docks<TabId>) => set({ ...state, docks });

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

/** The active Hub activation, captured before any asynchronous browser operation. */
export const browserScopeNow = () => scope;
export const webUrl = (tab: WebTab) => state.web[tab]?.url;
export const webOwner = (tab: WebTab) => state.web[tab]?.owner;

export const setViewer = (agent: string | null, expectedScope: BrowserScope) => {
  if (scope !== expectedScope || (viewer?.agentId ?? null) === agent) return;
  viewer = agent ? { scope, agentId: agent } : null;
  changed();
};
export const viewerOwnerNow = () => viewer;

export function ownsWeb(tab: WebTab, owner: BrowserOwner): boolean {
  return owner.scope === scope && webOwner(tab) === owner.agentId;
}

/** Dock and URL/owner are published together; background opens preserve the foreground selection. */
export function registerWeb(tab: WebTab, url: string, owner: BrowserOwner, dock: DockId) {
  if (owner.scope !== scope || !owner.agentId || state.web[tab]) throw new Error("浏览器标签归属已失效");
  const foreground = sameBrowserOwner(viewer, owner);
  const current = state.docks[dock];
  const docks = foreground
    ? moveTab(state.docks, tab, dock)
    : { ...state.docks, [dock]: { ...current, tabs: [...current.tabs, tab] } };
  if (foreground) {
    floatTab = tab;
    peek = true;
  }
  set({ docks, web: { ...state.web, [tab]: { url, owner: owner.agentId } } });
}

/** Late navigation callbacks cannot recreate a closed tab or write another Hub's layout. */
export function updateWeb(tab: WebTab, url: string, owner: BrowserOwner) {
  if (!ownsWeb(tab, owner) || webUrl(tab) === url) return;
  set({ ...state, web: { ...state.web, [tab]: { url, owner: owner.agentId } } });
}

/** Closing removes the dock entry, selection and saved page in one publication. */
export function removeWeb(tab: WebTab, owner: BrowserOwner) {
  if (!ownsWeb(tab, owner)) return false;
  if (floatTab === tab) floatTab = null;
  const web = { ...state.web };
  delete web[tab];
  const from = dockOf(state.docks, tab);
  const docks = closeTab(state.docks, tab);
  if (from && state.docks[from].active === tab) {
    const next = docks[from];
    const visible = next.tabs.filter((candidate) => !isWebTab(candidate) || web[candidate]?.owner === owner.agentId);
    if (next.active && !visible.includes(next.active)) docks[from] = { ...next, active: visible[0] ?? null };
  }
  set({ docks, web });
  return true;
}

/** The docks as they stand, for code outside React (a new browser tab's home dock). */
export const docksNow = (): Docks<TabId> => state.docks;

registerHostScoped({
  onSwitch: (_prev, hostId) => {
    scope = { hostId };
    state = load();
    floatTab = null;
    peek = false;
    viewer = null;
    changed();
  },
  onRemoved: (hostId) => {
    try {
      if (typeof localStorage !== "undefined") {
        localStorage.removeItem(scopedStorageKey(KEY, hostId));
      }
    } catch {
      // Ignore storage cleanup errors.
    }
  },
});

/** Internal store controller shared with `paneTabs.ts` and `panes.ts`. */
export const paneStore = {
  getState: () => state,
  setDocks,
  getFloatTab: () => floatTab,
  setFloatTab: (next: TabId | null) => {
    floatTab = next;
  },
  setPeek: (next: boolean) => {
    peek = next;
  },
  getView: () => view,
  subscribe,
};
