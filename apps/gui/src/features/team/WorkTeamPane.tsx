import { RoundPicker, RunSide, TeamPanel, TeamQuestions } from "../session";
import { ErrorBox } from "../../ui";
import { FileScopeProvider } from "../../ui/Prose";
import { WorkRoundEnding } from "./WorkRoundEnding";
import { useWorkPageData, type WorkContext } from "./useWorkPageData";

/** The route context available to the team tool pane. */
export type TeamPaneTarget = {
  context: WorkContext;
  selectedTask?: string;
};

/** The team tool tab owns the round picker, task route, approvals and team management. */
export function WorkTeamPane({ context, selectedTask }: TeamPaneTarget) {
  const questionId = context.target.questionId;
  const {
    detail, agents, rounds, selected, runDetail, currentRun, activity, taskActivity, tasks,
    allEnded, places, deleted, roundNo, reloadAll, asks, questionError,
  } = useWorkPageData(context, questionId);
  if (!detail.data) return detail.error ? <ErrorBox error={detail.error} /> : <p className="muted">加载中…</p>;

  const { work } = detail.data;
  const workId = work.id;
  const roundId = context.requestedRound;
  const ending = currentRun ? (
    <WorkRoundEnding run={currentRun} activity={activity} allEnded={allEnded} roundNo={roundNo} onDone={reloadAll} />
  ) : undefined;

  const picker = <RoundPicker workId={workId} agentId={context.target.agentId} rounds={rounds} places={places} selected={selected} deleted={deleted} />;
  // Before the first round, the same sidebar carries the team and its questions.
  const body = context.waitingForFocus ? (
    <span className="muted">加载中…</span>
  ) : context.focusError ? (
    <ErrorBox error={context.focusError} />
  ) : roundId && !currentRun ? (
    <ErrorBox error="本轮不存在或已删除" />
  ) : currentRun ? (
    <RunSide
      key={currentRun.id}
      work={work}
      run={currentRun}
      activity={activity}
      taskActivity={taskActivity}
      tasks={tasks}
      tasksLoading={!runDetail.data && !runDetail.error}
      agents={agents.data}
      asks={asks}
      questionError={questionError}
      picker={picker}
      ending={ending}
      selectedTask={selectedTask}
      detail={{ data: runDetail.data?.run.id === currentRun.id ? runDetail.data : undefined, error: runDetail.error }}
      agentId={context.target.agentId}
      questionId={questionId}
      onPlanDone={reloadAll}
    />
  ) : (
    <>
      <TeamQuestions items={asks} agents={agents.data} questionId={questionId} error={questionError} />
      <TeamPanel work={work} agents={agents.data} />
    </>
  );
  return <FileScopeProvider value={currentRun ? { kind: "run", run: currentRun.id } : null}>{body}</FileScopeProvider>;
}
