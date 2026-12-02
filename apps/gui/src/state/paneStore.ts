// Reactive pane layout persistence, focus/target tracking, and browser/viewer state.

import { restoreDocks, type Docks } from "../lib/docks.ts";
import { registerHostScoped, scopedStorageKey } from "../lib/hostScope.ts";
import { FRESH_TABS, isTab } from "./paneKinds.ts";
import type { TabId, Target, WebEntry, WebTab } from "./paneTypes.ts";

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
      return { docks: restoreDocks(saved, isTab, FRESH_TABS), web: readWeb(saved.web) };
    }
  } catch {
    // Fall through to the default.
  }
  return { docks: restoreDocks(null, isTab, FRESH_TABS), web: {} };
}

let state: Panes = load();
/** The conversation clicked last, and what a tab was opened for: not kept across reloads. */
let focus: string | null = null;
let target: Target | null = null;
/**
 * In the floating drawer both docks are one row of tabs: the one showing, and whether something
 * opened on purpose asked for the drawer (its tab may be in the bottom dock, which floating hides).
 */
let floatTab: TabId | null = null;
let peek = false;
const sessionTargets = new Map<string, Target | null>();
let view: { state: Panes; focus: string | null; target: Target | null; floatTab: TabId | null; peek: boolean } = {
  state,
  focus,
  target,
  floatTab,
  peek,
};

function changed() {
  view = { state, focus, target, floatTab, peek };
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

export const clearTarget = () => {
  target = null;
  changed();
};

/**
 * Where a browser tab's page was, kept with the layout (crossagents.panes) so the tabs come
 * back at the same pages after a reload.
 */
export const webUrl = (tab: WebTab) => state.web[tab]?.url;

/** The conversation (agent id) a browser tab belongs to; only that conversation's toolbar shows it. */
export const webOwner = (tab: WebTab) => state.web[tab]?.owner;

/** Remembers where `tab` is and whose it is; the page calls this on every navigation. */
export function rememberWeb(tab: WebTab, url: string, owner: string) {
  const known = state.web[tab];
  if (known?.url === url && known.owner === owner) return;
  set({ ...state, web: { ...state.web, [tab]: { url, owner } } });
}

/** The conversation (agent id) whose toolbars are on screen now; a tab the person opens is its. */
let viewer: string | null = null;
export const setViewer = (agent: string | null) => {
  viewer = agent;
};
export const viewerNow = () => viewer;

/** The docks as they stand, for code outside React (a new browser tab's home dock). */
export const docksNow = (): Docks<TabId> => state.docks;

registerHostScoped({
  onSwitch: () => {
    state = load();
    focus = null;
    target = null;
    floatTab = null;
    peek = false;
    viewer = null;
    sessionTargets.clear();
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
  setState: set,
  setDocks,
  getFocus: () => focus,
  setFocus: (next: string | null) => {
    focus = next;
  },
  getTarget: () => target,
  setTarget: (next: Target | null) => {
    target = next;
  },
  getFloatTab: () => floatTab,
  setFloatTab: (next: TabId | null) => {
    floatTab = next;
  },
  setPeek: (next: boolean) => {
    peek = next;
  },
  sessionTargets,
  changed,
  getView: () => view,
  subscribe,
};
