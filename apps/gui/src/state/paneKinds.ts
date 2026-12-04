import { dockOf, type Docks } from "../lib/docks.ts";
import type { PaneKind, TabId } from "./paneTypes.ts";

const LABELS: Record<PaneKind, string> = {
  team: "团队",
  files: "文件",
  events: "事件流",
  graph: "提交图",
  background: "后台",
};

/** Raw hub events: shown by the dev server and `preview:mock`, not by a packaged build. */
export const DEBUG_PANES = __BUILD__.dev || __MOCK__;

/** Supported tool kinds, in display order. */
export const PANE_KINDS: { kind: PaneKind; label: string }[] = (Object.keys(LABELS) as PaneKind[])
  .filter((k) => (k !== "events" || DEBUG_PANES))
  .map((kind) => ({ kind, label: LABELS[kind] }));

/** Any current tool kind. */
const isKind = (k: unknown): k is PaneKind => typeof k === "string" && Object.hasOwn(LABELS, k);

/** Whether this build supports the pane kind (事件流 only where debugging is on). */
export const offered = (k: PaneKind) => PANE_KINDS.some((p) => p.kind === k);

/**
 * Whether a saved layout may name `k`: an offered pane, a terminal, or a browser page.
 * Removed kinds are dropped on load.
 */
export const isTab = (k: unknown): k is TabId =>
  (typeof k === "string" && (k.startsWith("term:") || k.startsWith("web:"))) || (isKind(k) && offered(k));

/** Whether the tab names a non-terminal, non-browser pane. */
export const isPaneKind = isKind;

/** What a tab is called. */
export const paneLabel = (k: PaneKind) => LABELS[k];

/** The tabs a first start has, all on the right. */
export const FRESH_TABS: TabId[] = PANE_KINDS.map((p) => p.kind).filter((k) => k !== "events");

/** Kinds with no tab now, for a dock's + menu. */
export const closedKinds = (docks: Docks<TabId>) => PANE_KINDS.filter((p) => p.kind !== "team" && !dockOf(docks, p.kind));
