// The tabs around conversations (panes.ts): a browser-like row of them in each dock, on the right
// and under the conversations — 文件 (the workspace's files), 任务 (a task's details), 提交图
// (commits), and 后台 (the agents' reminders and watches, the tasks being verified); 改动 (what a
// turn changed) only when a 「查看改动」 opened it. 事件流 (raw hub events, for debugging) is offered only
// where debugging is on (panes.ts `PANE_KINDS`). Tabs show the focused conversation, or what was
// opened on purpose (panes.ts `target`); nothing from another conversation mixes in. When docking
// would squeeze the conversation, both docks are one row in a drawer over the page.

import { useEffect } from "react";
import { useAgents } from "../state/agents";
import { visibleTabs } from "../lib/browserTabs";
import { shownTab, type Dock, type DockId } from "../lib/docks";
import { setViewer, webOwner } from "../state/paneStore";
import { closeBottom, useLayout } from "../state/panes";
import { isPaneKind, paneLabel } from "../state/paneKinds";
import { isWebTab, type TabId } from "../state/paneTypes";
import { usePlatform } from "../platform";
import { FollowButton, ToolDockBody } from "./ToolPaneBody";
import { TabRow } from "./tabs";
import { useTabShows } from "./terminal";
import { Icon } from "../ui";
import tc from "./ToolColumn.module.css";

/** The panel covers the conversation (medium) or is a page of its own (narrow) instead of sitting beside it. */
export function useToolsFloat() {
  return usePlatform().layout !== "wide";
}

/**
 * `dock`: which dock this is. `follow`: the conversation the tabs follow (session routes).
 * `task`: the task the route opened (run routes). `run`: the routed run, whose branches 提交图
 * shows. `onClose` folds the right dock; `onCloseTask` is for closing the route's task's tab.
 */
export function ToolColumn({ dock, follow, task, run, onClose, onCloseTask }: { dock: DockId; follow?: string; task?: { run: string; task: string }; run?: string; onClose: () => void; onCloseTask?: () => void }) {
  const { state, target, floatTab } = useLayout();
  const narrow = useToolsFloat();
  const { right, bottom } = state.docks;
  // Floating, there is one row: the bottom dock's tabs follow the right dock's.
  const all: Dock<TabId> = narrow ? { tabs: [...right.tabs, ...bottom.tabs], active: floatTab ?? right.active, open: true } : state.docks[dock];
  // Another project's terminals keep their place in the row, out of sight.
  const shows = useTabShows();
  // A browser tab is only in the toolbar of the conversation it belongs to (lib/browserTabs.ts).
  const agents = useAgents();
  const viewer = agents.data?.find((a) => follow && a.id === follow)?.id ?? null;
  useEffect(() => setViewer(viewer), [viewer]);
  const mine = visibleTabs(all.tabs, viewer, (t) => (isWebTab(t) ? webOwner(t) : undefined));
  const shown = { ...all, tabs: mine.filter(shows) };
  const kind = shownTab(shown);
  return (
    <div className={`tool-column ${narrow ? "narrow" : ""}`} data-tabdock={dock}>
      <section className={tc.toolPane} aria-label={kind && isPaneKind(kind) ? paneLabel(kind) : undefined}>
        <header className="tool-head">
          <TabRow dock={dock} tabs={shown.tabs} active={kind} narrow={narrow} onCloseTask={task ? onCloseTask : undefined} />
          {kind && isPaneKind(kind) && <FollowButton kind={kind} follow={follow} target={target} />}
          {dock === "right" ? (
            <button className="ghost icon" onClick={onClose} title="收起工具列" aria-label="收起工具列">
              <Icon name="panel" size={15} />
            </button>
          ) : (
            <button className="ghost icon" onClick={closeBottom} title="收起下方面板" aria-label="收起下方面板">
              <Icon name="chevron" size={15} />
            </button>
          )}
        </header>
        {kind && <ToolDockBody kind={kind} dock={dock} follow={follow} target={target} routeTask={task} routeRun={run} />}
      </section>
    </div>
  );
}
