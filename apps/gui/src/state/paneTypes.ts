import type { DockId } from "../lib/docks.ts";

export type PaneKind = "changes" | "files" | "task" | "events" | "graph" | "background";
/** A terminal's tab, by its id in the hub. */
export type TermTab = `term:${string}`;
/** A built-in browser tab (browser.tsx): its page is the `<id>`, the tab is `web:<id>`. */
export type WebTab = `web:${string}`;
export type TabId = PaneKind | TermTab | WebTab;

export const isTermTab = (tab: TabId): tab is TermTab => tab.startsWith("term:");
export const termTab = (id: string): TermTab => `term:${id}`;
export const isWebTab = (tab: TabId): tab is WebTab => tab.startsWith("web:");
export const webTab = (id: string): WebTab => `web:${id}`;

export type DockTarget = DockId;

/** What a pane was opened for: an agent's turn (and file), or a task. */
export type Target = { agent?: string; turn?: string; file?: string; run?: string; task?: string };

/** What a saved browser tab remembers: its page, and the conversation (agent id) it belongs to. */
export type WebEntry = { url: string; owner: string };
