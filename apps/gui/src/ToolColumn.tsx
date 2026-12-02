// The tabs around conversations (panes.ts): a browser-like row of them in each dock, on the right
// and under the conversations — 文件 (the workspace's files), 任务 (a task's details), 提交图
// (commits), and 后台 (the agents' reminders and watches, the tasks being verified); 改动 (what a
// turn changed) only when a 「查看改动」 opened it. 事件流 (raw hub events, for debugging) is offered only
// where debugging is on (panes.ts `PANE_KINDS`). Tabs show the focused conversation, or what was
// opened on purpose (panes.ts `target`); nothing from another conversation mixes in. When docking
// would squeeze the conversation, both docks are one row in a drawer over the page.

import { useEffect } from "react";
import { CommitGraphView } from "./commitgraph";
import { useAgents } from "./components";
import { BrowserBody } from "./features/browser";
import { BackgroundPane } from "./features/tools/BackgroundPanePage";
import { ChangesPane, EventsPane } from "./features/tools/ChangesEventsPage";
import { TaskPane } from "./features/tools/TaskPanePage";
import { FilesPane } from "./FileViewer";
import { visibleTabs } from "./lib/browserTabs";
import { shownTab, type Dock, type DockId } from "./lib/docks";
import { isAgent } from "./lib/text";
import { clearTarget, setViewer, webOwner } from "./paneStore";
import { closeBottom, useLayout } from "./panes";
import { isPaneKind, paneLabel } from "./paneKinds";
import { isTermTab, isWebTab, type PaneKind, type TabId, type Target } from "./paneTypes";
import { usePlatform } from "./platform";
import { TabRow } from "./tabs";
import { TerminalBody, useTabShows } from "./terminal";
import { Icon } from "./ui";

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
  const viewer = agents.data?.find((a) => follow && isAgent(a, follow))?.id ?? null;
  useEffect(() => setViewer(viewer), [viewer]);
  const mine = visibleTabs(all.tabs, viewer, (t) => (isWebTab(t) ? webOwner(t) : undefined));
  const shown = { ...all, tabs: mine.filter(shows) };
  const kind = shownTab(shown);
  return (
    <div className={`tool-column ${narrow ? "narrow" : ""}`} data-tabdock={dock}>
      <section className="tool-pane" aria-label={kind && isPaneKind(kind) ? paneLabel(kind) : undefined}>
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
        {kind &&
          (isTermTab(kind) ? (
            <TerminalBody tab={kind} dock={dock} />
          ) : isWebTab(kind) ? (
            <BrowserBody key={kind} tab={kind} />
          ) : (
            <PaneBody kind={kind} follow={follow} target={target} routeTask={task} routeRun={run} />
          ))}
      </section>
    </div>
  );
}

/** The target if it may show here: an agent opened on purpose wins over the focused conversation. */
function useSafeTarget(follow: string | undefined, target: Target | null) {
  const agents = useAgents();
  const sameAgent = follow && target?.agent && agents.data?.some((a) => isAgent(a, follow) && isAgent(a, target.agent!));
  return follow && target?.agent !== follow && !sameAgent ? null : target;
}

function FollowButton({ kind, follow, target }: { kind: PaneKind; follow?: string; target: Target | null }) {
  const safeTarget = useSafeTarget(follow, target);
  if (kind === "task" || !safeTarget?.agent || safeTarget.agent === follow) return null;
  return (
    <button className="ghost small" onClick={clearTarget} title="回到当前对话">
      跟随对话
    </button>
  );
}

function PaneBody({ kind, follow, target, routeTask, routeRun }: { kind: PaneKind; follow?: string; target: Target | null; routeTask?: { run: string; task: string }; routeRun?: string }) {
  const safeTarget = useSafeTarget(follow, target);
  const agent = safeTarget?.agent ?? follow;
  return (
    <div className={`tool-body ${kind === "graph" ? "tool-body-graph" : kind === "files" ? "tool-body-files" : ""}`}>
      {kind === "changes" && (agent ? <ChangesPane key={agent} agent={agent} target={target?.agent === agent ? target : null} /> : <Blank text="打开一个会话，这里显示它每一轮改了什么。" />)}
      {kind === "files" &&
        (routeRun ? (
          <FilesPane key={routeRun} scope={{ kind: "run", run: routeRun }} />
        ) : agent ? (
          <FilesPane key={agent} scope={{ kind: "agent", agent }} />
        ) : (
          <Blank text="打开一个对话，这里显示它工作目录里的文件。" />
        ))}
      {kind === "task" && <TaskPane key={follow} follow={follow} target={safeTarget} routeTask={routeTask} />}
      {kind === "events" && (agent ? <EventsPane key={agent} agent={agent} /> : <Blank text="打开一个会话，这里显示它的原始 hub 事件。" />)}
      {kind === "graph" &&
        (routeRun ? (
          <CommitGraphView key={routeRun} scope={{ kind: "run", run: routeRun }} />
        ) : agent ? (
          <CommitGraphView key={agent} scope={{ kind: "agent", agent }} />
        ) : (
          <Blank text="打开一个对话，这里显示它的提交图。" />
        ))}
      {kind === "background" && <BackgroundPane follow={agent} routeRun={routeRun ?? routeTask?.run} />}
    </div>
  );
}

function Blank({ text }: { text: string }) {
  return <p className="muted small tool-blank">{text}</p>;
}
