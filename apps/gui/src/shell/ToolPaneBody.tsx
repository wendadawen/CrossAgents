import { CommitGraphView } from "../views/widgets/commitgraph";
import { BrowserBody } from "../features/browser";
import { FilesPane } from "../features/files";
import { BackgroundPane } from "../features/tools/BackgroundPanePage";
import { ChangesPane, EventsPane } from "../features/tools/ChangesEventsPage";
import { TaskPane } from "../features/tools/TaskPanePage";
import type { DockId } from "../lib/docks";
import { clearTarget } from "../state/paneStore";
import { isTermTab, isWebTab, type PaneKind, type TabId, type Target } from "../state/paneTypes";
import { TerminalBody } from "./terminal";

/** The target if it may show here: an agent opened on purpose wins over the focused conversation. */
function useSafeTarget(follow: string | undefined, target: Target | null) {
  return follow && target?.agent !== follow ? null : target;
}

export function FollowButton({ kind, follow, target }: { kind: PaneKind; follow?: string; target: Target | null }) {
  const safeTarget = useSafeTarget(follow, target);
  if (kind === "task" || !safeTarget?.agent || safeTarget.agent === follow) return null;
  return (
    <button className="ghost small" onClick={clearTarget} title="回到当前对话">
      跟随对话
    </button>
  );
}

export function ToolDockBody({
  kind,
  dock,
  follow,
  target,
  routeTask,
  routeRun,
}: {
  kind: TabId;
  dock: DockId;
  follow?: string;
  target: Target | null;
  routeTask?: { run: string; task: string };
  routeRun?: string;
}) {
  if (isTermTab(kind)) return <TerminalBody tab={kind} dock={dock} />;
  if (isWebTab(kind)) return <BrowserBody key={kind} tab={kind} />;
  return <PaneBody kind={kind} follow={follow} target={target} routeTask={routeTask} routeRun={routeRun} />;
}

function PaneBody({
  kind,
  follow,
  target,
  routeTask,
  routeRun,
}: {
  kind: PaneKind;
  follow?: string;
  target: Target | null;
  routeTask?: { run: string; task: string };
  routeRun?: string;
}) {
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
