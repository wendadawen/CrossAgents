import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

const read = (file: string) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
const exists = (file: string) => existsSync(new URL(`../${file}`, import.meta.url));

test("task detail is a context route and the obsolete tool kinds have no implementation", () => {
  const route = read("app/useAppRouteState.ts");
  const work = read("features/team/WorkTeamPane.tsx");
  const side = read("features/session/RunSidePanel.tsx");
  const tasks = read("features/session/RunSideTasks.tsx");
  assert.match(route, /const routeTask\s*=/);
  assert.doesNotMatch(route, /routeTool|taskOnRight|onCloseTask|graphRoute/);
  assert.match(work, /<RunSide[^>]*selectedTask=\{selectedTask\}/);
  assert.match(side, /<RunSideTasks[^>]*selectedTask=\{selectedTask\}/);
  assert.match(tasks, /<TaskDetail[^>]*taskId=\{selectedTask\}/);
  assert.doesNotMatch(side + tasks, /useState[^\n]*[Tt]ask/);
  assert.doesNotMatch(read("state/paneTypes.ts"), /"changes"|"task"/);
  assert.doesNotMatch(read("state/paneKinds.ts"), /changes:|task:/);
  assert.doesNotMatch(read("shell/ToolPaneBody.tsx"), /ChangesPane|TaskPane/);
  assert.doesNotMatch(read("shell/tabs.tsx"), /onCloseTask/);
  assert.equal(exists("features/tools/TaskPanePage.tsx"), false);
  assert.equal(exists("features/tools/ChangesEventsPage.tsx"), false);
});

test("team context is a route-scoped tab of the single tool column", () => {
  const page = read("features/session/SessionPage.tsx");
  const dock = read("features/session/SessionDock.tsx");
  const panel = read("features/session/RunSidePanel.tsx");
  const needs = read("features/session/RunSideNeeds.tsx");
  const connected = read("features/session/RunSidePage.tsx");
  const work = read("features/team/WorkTeamPane.tsx");
  const shell = read("shell/ToolColumn.tsx");
  const route = read("app/useAppRouteState.ts");
  assert.equal(exists("features/session/SessionRail.tsx"), false);
  assert.equal(exists("features/session/SessionRail.module.css"), false);
  assert.equal(exists("features/session/useRailWidth.ts"), false);
  assert.equal(exists("shell/rail.tsx"), false);
  assert.doesNotMatch(page + read("features/session/sessionContext.tsx"), /SideSlot|sideRequested|sideLabel|drawerRef/);
  assert.match(route, /context\.target\.workId/);
  assert.match(route, /openTool\("team"\)/);
  assert.match(shell, /tab !== "team" \|\|/);
  assert.match(read("shell/ToolPaneBody.tsx"), /<WorkTeamPane/);
  assert.doesNotMatch(read("shell/ToolPaneBody.tsx") + shell, /views\/(?:Work|useWorkPageData)/);
  assert.equal(exists("views/useWorkPageData.ts"), false);
  assert.doesNotMatch(work, /from ["'].*views\//);
  assert.match(read("state/paneKinds.ts"), /team: "团队"/);
  assert.match(page, /pendingPlans=\{teamPane \? \[\] : view\.pendingPlans\}/);
  assert.match(dock, /\{!teamPane && \([\s\S]*?<QuestionCards/);
  assert.match(panel, /<RunNeedsView/);
  assert.match(needs, /<PlanDock[^>]*placement="context"/);
  assert.match(needs, /<ContextQuestions/);
  assert.match(connected, /<ContextQuestions/);
  assert.match(work, /<TeamQuestions/);
  assert.match(panel, /<RoundSettings/);
  assert.equal(exists("features/session/InlineNeeds.tsx"), false);
  assert.doesNotMatch(read("styles/session.css"), /\.(inline-needs|in-head)\b/);
  assert.doesNotMatch(work + read("features/team/WorkRoundEnding.tsx"), /place="top"|bottom=\{bottom\}/);
  assert.doesNotMatch(read("features/session/WorkSide.module.css"), /\.dock\b|\.convo\b/);
});

test("the commit graph is the one tool entry, with no duplicate menu or transcript link", () => {
  for (const file of ["features/session/SessionMoreMenu.tsx", "features/session/LiveStatus.tsx", "features/session/TaskCardBody.tsx", "ui/TaskChanges.tsx", "features/team/RunEnding.tsx"]) {
    assert.doesNotMatch(read(file), /查看改动|看改动|openTool\("(?:graph|changes)"\)/, file);
  }
  const graph = read("views/widgets/commitgraph.tsx");
  assert.match(graph, /export function CommitGraphView/);
  assert.match(graph, /layoutGraph\(graph\.data\)/);
  assert.match(graph, /<CommitDiff/);
  assert.match(graph, /<DiffView/);
  assert.doesNotMatch(graph, /GraphView\s*=|TurnDiffs?|RunChanges|viewPicker|对话轮次|本轮差异|>提交<|差异范围/);
  assert.doesNotMatch(read("shell/ToolPaneBody.tsx"), /<CommitGraphView[^>]*conversation=/);
  assert.doesNotMatch(read("views/widgets/CommitGraph.module.css"), /\.(?:viewPicker|turnPicker)\b/);
  assert.doesNotMatch(read("features/team/useRunEnding.ts"), /useRunChangesDiff/);
  assert.equal(exists("views/widgets/review.tsx"), false);
  assert.doesNotMatch(read("ui/RunWidgets.module.css"), /\.(?:reviewFiles?|runChanges|review)\b/);
  assert.doesNotMatch(read("lib/diff.ts"), /activeTurnDiffState|turnDiffKey|TurnDiffState/);
});

test("team title uses the shared title editor contract", () => {
  assert.match(read("views/Work.tsx"), /className="title ca-chat-title name-button"/);
  assert.doesNotMatch(read("views/Work.tsx"), /workTitleInput|workTitleBtn/);
});

test("active work uses an accessible status dot and keeps task identity and other statuses", () => {
  const title = read("features/session/SessionHeaderTitle.tsx");
  const progress = read("features/session/RunSideProgress.tsx");
  const panel = read("features/session/RunSidePanel.tsx");
  const tasks = read("features/session/RunSideTasks.tsx");
  const picker = read("features/session/WorkRoundPicker.tsx");
  for (const source of [title, progress, tasks, picker]) {
    assert.match(source, /tone === "act" \? <Dot status="doing" label=\{([\w.]+)\} \/> : \1\b/);
    assert.match(source, /aria-label=\{/);
  }
  assert.match(title, /#\{task.key\}/);
  assert.match(panel, /import \{ runWord \} from "\.\.\/\.\.\/lib\/runDelivery"/);
  assert.match(panel, /const word = runWord\(run, activity\)/);
  assert.match(panel, /<Progress\s+run=\{run\}\s+word=\{word\}/);
  assert.match(progress, /title=\{<StateWordV3 word=\{word\} tip=\{tip\} \/>\}/);
  assert.match(progress, /role="status" title=\{tip\} aria-label=\{word\.word\}/);
  assert.match(read("ui/Dot.tsx"), /role="img" aria-label=/);
});

test("the header, close button and shortcut use the route's single control", () => {
  const app = read("App.tsx");
  const route = read("app/useAppRouteState.ts");
  assert.match(route, /const toolControl = \{ open: panelOpen, toggle:/);
  assert.match(app, /toolControl=\{state.toolControl\}/);
  assert.match(read("features/session/SessionHeader.tsx"), /onClick=\{toolControl.toggle\}/);
  assert.match(read("app/useAppShortcuts.ts"), /toolsKey.current = toolControl.toggle/);
  assert.match(read("shell/ToolColumn.tsx"), /onClick=\{onClose\}/);
  assert.doesNotMatch(read("lib/preferencesTransfer.ts"), /crossagents\.rail/);
});

test("obsolete rail presentation code and gesture hooks are absent", () => {
  assert.doesNotMatch(read("features/session/ContextUsageButton.tsx"), /ctxPopRail|ctxRailBtn|variant === "rail"/);
  assert.doesNotMatch(read("features/session/ContextUsage.module.css"), /ctxPopRail|ctxRailBtn/);
  assert.doesNotMatch(read("app/useSwipeBack.ts"), /rail-drawer/);
  assert.doesNotMatch(read("ui/RunWidgets.module.css"), /:global\(\.rail\)/);
});

test("round ending presentation and actions live in the shared team feature", () => {
  const pane = read("features/team/WorkTeamPane.tsx");
  const ending = read("features/team/RunEnding.tsx");
  const round = read("features/team/WorkRoundEnding.tsx");
  const actions = read("features/team/useRunEnding.ts");
  assert.doesNotMatch(pane + ending + round + actions, /from ["'].*views\//);
  assert.match(pane, /import \{ WorkRoundEnding \} from "\.\/WorkRoundEnding"/);
  assert.match(pane, /<WorkRoundEnding\b/);
  assert.doesNotMatch(read("app/useAppRouteState.ts"), /RoundEnding/);
  for (const file of ["views/Run.tsx", "views/WorkRoundEnding.tsx", "views/useRunEnding.ts"]) {
    assert.equal(exists(file), false, file);
  }
  assert.match(ending, /awaitsLanding\(run\)/);
  assert.match(round, /awaitsLanding\(run\)/);
  assert.match(read("features/wait/model.ts"), /awaitsLanding\(run\)/);
  assert.doesNotMatch(ending + round + read("features/wait/model.ts"), /nothing_to_land/);
});
