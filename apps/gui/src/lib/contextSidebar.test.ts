import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

const read = (file: string) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
const exists = (file: string) => existsSync(new URL(`../${file}`, import.meta.url));

test("task detail is a context route and the obsolete tool kinds have no implementation", () => {
  const route = read("app/useAppRouteState.ts");
  const work = read("views/Work.tsx");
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
  assert.doesNotMatch(read("shell/ToolPaneBody.tsx"), /ChangesPane|TaskPane|routeTask/);
  assert.doesNotMatch(read("shell/tabs.tsx"), /onCloseTask/);
  assert.equal(exists("features/tools/TaskPanePage.tsx"), false);
  assert.equal(exists("features/tools/ChangesEventsPage.tsx"), false);
});

test("one sidebar renders team context on either width and owns the team's approvals", () => {
  const rail = read("features/session/SessionRail.tsx");
  const page = read("features/session/SessionPage.tsx");
  const dock = read("features/session/SessionDock.tsx");
  const panel = read("features/session/RunSidePanel.tsx");
  const needs = read("features/session/RunSideNeeds.tsx");
  const connected = read("features/session/RunSidePage.tsx");
  const work = read("views/Work.tsx");
  assert.equal((rail.match(/<aside\b/g) ?? []).length, 1);
  assert.equal((rail.match(/\{side\}/g) ?? []).length, 1);
  assert.match(rail, /<ResizeBar/);
  assert.match(rail, /role=\{drawer \? "dialog"/);
  assert.match(page, /pendingPlans=\{side \? \[\] : view\.pendingPlans\}/);
  assert.match(dock, /\{!hasSide && \([\s\S]*?<QuestionCards/);
  assert.match(panel, /<RunNeedsView/);
  assert.match(needs, /<PlanDock[^>]*placement="context"/);
  assert.match(needs, /<ContextQuestions/);
  assert.match(connected, /<ContextQuestions/);
  assert.match(work, /<TeamQuestions/);
  assert.match(panel, /<RoundSettings/);
  assert.equal(exists("features/session/InlineNeeds.tsx"), false);
  assert.doesNotMatch(read("styles/session.css"), /\.(inline-needs|in-head)\b/);
  assert.doesNotMatch(work + read("views/WorkRoundEnding.tsx"), /place="top"|bottom=\{bottom\}/);
  assert.doesNotMatch(read("features/session/WorkSide.module.css"), /\.dock\b|\.convo\b/);
});

test("the commit graph is the one tool entry, with no duplicate menu or transcript link", () => {
  for (const file of ["features/session/SessionMoreMenu.tsx", "features/session/LiveStatus.tsx", "features/session/TaskCardBody.tsx", "ui/TaskChanges.tsx", "views/Run.tsx"]) {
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
  assert.doesNotMatch(read("views/useRunEnding.ts"), /useRunChangesDiff/);
  assert.equal(exists("views/widgets/review.tsx"), false);
  assert.doesNotMatch(read("ui/RunWidgets.module.css"), /\.(?:reviewFiles?|runChanges|review)\b/);
  assert.doesNotMatch(read("lib/diff.ts"), /activeTurnDiffState|turnDiffKey|TurnDiffState/);
});

test("team title uses the shared title editor contract", () => {
  assert.match(read("views/Work.tsx"), /className="title ca-chat-title name-button"/);
  assert.doesNotMatch(read("views/Work.tsx"), /workTitleInput|workTitleBtn/);
});
