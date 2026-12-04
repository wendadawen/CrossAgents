// A built-in browser tab is visible and operable only within its owning Hub activation
// and conversation. The persisted owner id is interpreted only within the active Hub.
import { shownTab, type Dock } from "./docks.ts";

export const OTHER_CONVERSATION = "这个标签属于另一个对话";

/** An activation is unique even when a Hub is switched away from and then revisited. */
export type BrowserScope = Readonly<{ hostId: string }>;
export type BrowserOwner = Readonly<{ scope: BrowserScope; agentId: string }>;

export function sameBrowserOwner(a: BrowserOwner | null, b: BrowserOwner | null): boolean {
  return !!a && !!b && !!a.agentId && a.scope === b.scope && a.agentId === b.agentId;
}

/** The tabs this conversation can see, including the context tools shared between conversations. */
export function visibleTabs<T extends string>(tabs: readonly T[], scope: BrowserScope, viewer: BrowserOwner | null, ownerOf: (tab: T) => string | undefined): T[] {
  return tabs.filter((tab) => !tab.startsWith("web:") || (viewer?.scope === scope && !!viewer.agentId && viewer.agentId === ownerOf(tab)));
}

export function visibleDock<T extends string>(dock: Dock<T>, scope: BrowserScope, viewer: BrowserOwner | null, ownerOf: (tab: T) => string | undefined, shows: (tab: T) => boolean): Dock<T> {
  const tabs = visibleTabs(dock.tabs, scope, viewer, ownerOf).filter(shows);
  const visible = { ...dock, tabs };
  const active = dock.active?.startsWith("web:") && !tabs.includes(dock.active)
    ? tabs.find((tab) => tab.startsWith("web:")) ?? shownTab(visible)
    : shownTab(visible);
  return { ...visible, active };
}
