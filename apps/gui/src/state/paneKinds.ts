import { dockOf, type Docks } from "../lib/docks.ts";
import type { PaneKind, TabId } from "./paneTypes.ts";

const LABELS: Record<PaneKind, string> = {
  changes: "改动",
  files: "文件",
  task: "任务",
  events: "事件流",
  graph: "提交图",
  background: "后台",
};

/** Raw hub events: shown by the dev server and `preview:mock`, not by a packaged build. */
export const DEBUG_PANES = __BUILD__.dev || __MOCK__;

/** Opened only from a link that asks for it (「查看改动」): never offered, never kept across reloads. */
const ON_DEMAND: ReadonlySet<PaneKind> = new Set(["changes"]);

/** What the tool column's menu offers, in order. */
export const PANE_KINDS: { kind: PaneKind; label: string }[] = (Object.keys(LABELS) as PaneKind[])
  .filter((k) => (k !== "events" || DEBUG_PANES) && !ON_DEMAND.has(k))
  .map((kind) => ({ kind, label: LABELS[kind] }));

/** Any kind a saved layout may name — including a pane the menu no longer offers, so `load` can recognise it. */
const isKind = (k: unknown): k is PaneKind => typeof k === "string" && k in LABELS;

/** Whether this build offers `kind` in a dock's + menu (事件流 only where debugging is on; 改动 never). */
export const offered = (k: PaneKind) => PANE_KINDS.some((p) => p.kind === k);

/**
 * Whether a saved layout may name `k`: an offered pane, a terminal, or a browser page.
 * A saved 改动 or 活动 (no longer a pane) is dropped on load.
 */
export const isTab = (k: unknown): k is TabId =>
  (typeof k === "string" && (k.startsWith("term:") || k.startsWith("web:"))) || (isKind(k) && offered(k));

/** Whether this build offers `kind` in its menu. */
export const isPaneKind = isKind;

/** What a tab is called. */
export const paneLabel = (k: PaneKind) => LABELS[k];

/** The tabs a first start has, all on the right. */
export const FRESH_TABS: TabId[] = PANE_KINDS.map((p) => p.kind).filter((k) => k !== "events");

/** Kinds with no tab now, for a dock's + menu. */
export const closedKinds = (docks: Docks<TabId>) => PANE_KINDS.filter((p) => !dockOf(docks, p.kind));
