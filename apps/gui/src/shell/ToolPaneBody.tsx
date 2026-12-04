import { WorkTeamPane } from "../views/Work";
import type { TeamPaneTarget } from "../views/useWorkPageData";
import { CommitGraphView } from "../views/widgets/commitgraph";
import { BrowserBody } from "./browserDock";
import { FilesPane } from "../features/files";
import { BackgroundPane } from "../features/tools/BackgroundPanePage";
import { EventsPane } from "../features/tools/EventsPanePage";
import type { DockId } from "../lib/docks";
import { isTermTab, isWebTab, type PaneKind, type TabId } from "../state/paneTypes";
import { TerminalBody } from "./terminal";

export function ToolDockBody({
  kind,
  dock,
  follow,
  routeRun,
  team,
}: {
  kind: TabId;
  dock: DockId;
  follow?: string;
  routeRun?: string;
  team: TeamPaneTarget | null;
}) {
  if (isTermTab(kind)) return <TerminalBody tab={kind} dock={dock} />;
  if (isWebTab(kind)) return <BrowserBody key={kind} tab={kind} />;
  if (kind === "team") return team && <div className="tool-body tool-body-team"><WorkTeamPane key={team.context.target.workId} {...team} /></div>;
  return <PaneBody kind={kind} follow={follow} routeRun={routeRun} />;
}

function PaneBody({
  kind,
  follow,
  routeRun,
}: {
  kind: Exclude<PaneKind, "team">;
  follow?: string;
  routeRun?: string;
}) {
  const agent = follow;
  return (
    <div className={`tool-body ${kind === "graph" ? "tool-body-graph" : kind === "files" ? "tool-body-files" : ""}`}>
      {kind === "files" &&
        (routeRun ? (
          <FilesPane key={routeRun} scope={{ kind: "run", run: routeRun }} />
        ) : agent ? (
          <FilesPane key={agent} scope={{ kind: "agent", agent }} />
        ) : (
          <Blank text="打开一个对话，这里显示它工作目录里的文件。" />
        ))}
      {kind === "events" && (agent ? <EventsPane key={agent} agent={agent} /> : <Blank text="打开一个会话，这里显示它的原始 hub 事件。" />)}
      {kind === "graph" &&
        (routeRun ? (
          <CommitGraphView key={routeRun} scope={{ kind: "run", run: routeRun }} />
        ) : agent ? (
          <CommitGraphView key={agent} scope={{ kind: "agent", agent }} />
        ) : (
          <Blank text="打开一个对话，这里显示它的提交图。" />
        ))}
      {kind === "background" && <BackgroundPane follow={agent} routeRun={routeRun} />}
    </div>
  );
}

function Blank({ text }: { text: string }) {
  return <p className="muted small tool-blank">{text}</p>;
}
