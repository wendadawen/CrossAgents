// Whose a built-in browser tab is. A web tab belongs to one conversation (an agent id): the one
// whose agent opened it, or whose toolbar the person opened it in. Only that conversation's
// toolbar shows it and only its agent may drive it. Pure; tested in browserTabs.test.ts.
// A tab with no owner (a saved layout from before owners) belongs to nobody and is dropped.

/** What an agent is told when it names a tab of another conversation. */
export const OTHER_CONVERSATION = "这个标签属于另一个对话";

/** Whether a tab owned by `owner` belongs in the toolbar of conversation `viewer`. */
export const ownedBy = (owner: string | undefined, viewer: string | null | undefined): boolean => !!owner && !!viewer && owner === viewer;

/** The tabs this conversation's toolbar shows: its own web tabs, and every tab that is not a web tab. */
export function visibleTabs<T extends string>(tabs: readonly T[], viewer: string | null | undefined, ownerOf: (tab: T) => string | undefined): T[] {
  return tabs.filter((tab) => !tab.startsWith("web:") || ownedBy(ownerOf(tab), viewer));
}

/** Why `agent` may not drive a tab owned by `owner`, or null when it may. */
export const refusal = (owner: string | undefined, agent: string): string | null => (ownedBy(owner, agent) ? null : OTHER_CONVERSATION);

/** The web tabs whose conversation is gone (archived, deleted) or unknown: they are to be closed. */
export function orphanTabs<T extends string>(tabs: readonly T[], live: ReadonlySet<string>, ownerOf: (tab: T) => string | undefined): T[] {
  return tabs.filter((tab) => {
    if (!tab.startsWith("web:")) return false;
    const owner = ownerOf(tab);
    return !owner || !live.has(owner);
  });
}
