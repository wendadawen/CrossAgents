import { useMemo, type ReactNode } from "react";
import type { Run } from "@bindings/Run";
import type { Work } from "@bindings/Work";
import type { WorkRound } from "@bindings/WorkRound";
import { RoundPicker, RunSide, TeamPanel, TeamQuestions, ProgressStrip, SessionView, type RoundMark } from "../session";
import { headWord } from "../../lib/runDelivery";
import { sessionTitleText, workSessionTitle } from "../../lib/sessionTitle";
import { activityWord } from "../../lib/taskWord";
import type { ToolControl } from "../../state/paneTypes";
import type { TeamPaneTarget, WorkContext } from "../../lib/useWorkContext";
import { ErrorBox } from "../../ui";
import { FileScopeProvider } from "../../ui/Prose";
import { WorkRoundEnding } from "./WorkRoundEnding";
import { useWorkPageData } from "./useWorkPageData";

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

/** How a round reads in the conversation's separators. */
function marksOf(runs: Run[], places: WorkRound[]): RoundMark[] {
  const byId = new Map(runs.map((run) => [run.id, run]));
  return places.flatMap((place) => {
    const run = byId.get(place.run_id);
    return run ? [{ id: run.id, n: place.round, title: run.title, status: run.status, activity: place.activity, at: run.created_at }] : [];
  });
}

/** The conversation half of the team, with round separators and its shared status header. */
export function WorkConversation({
  context,
  work,
  pageData,
  toolControl,
  focusMessageId,
  focusSegment,
  title,
  below,
}: {
  context: WorkContext;
  work: Work;
  pageData: ReturnType<typeof useWorkPageData>;
  toolControl: ToolControl;
  focusMessageId?: string;
  focusSegment?: string;
  title?: ReactNode;
  below?: ReactNode;
}) {
  const { agents, rounds, places, runDetail, currentRun, activity, taskActivity, tasks, reloadAll, waitingForPerson } = pageData;
  const roundId = context.requestedRound;
  const questionId = context.target.questionId;
  const conversation = context.target.agentId ?? work.lead;
  const isLead = conversation === work.lead;
  const identity = agents.data?.find((agent) => agent.id === conversation);
  const marks = useMemo(() => marksOf(rounds, places), [rounds, places]);

  const runState = currentRun ? headWord(currentRun, activity) : undefined;
  const word = waitingForPerson && (!runState || runState.tone === "act" || runState.tone === "wait")
    ? activityWord("waiting_human")
    : runState;

  return (
    <SessionView
      key={conversation}
      name={conversation}
      toolControl={toolControl}
      questionId={questionId}
      questionRoundId={questionId ? roundId : undefined}
      focusMessageId={focusMessageId}
      focusSegment={focusSegment}
      startRoundWorkId={isLead && !currentRun && !roundId && !context.waitingForFocus && !context.focusError ? work.id : undefined}
      historyOnly={identity?.team_work_id !== work.id}
      activeRun={isLead ? currentRun : undefined}
      contextRun={runDetail.data}
      onRunStopped={reloadAll}
      head={{
        title,
        loadingTitle: isLead ? sessionTitleText(workSessionTitle(work)) : identity?.name,
        state: word,
        below,
        sub: currentRun ? <ProgressStrip run={currentRun} taskActivity={taskActivity} tasks={tasks} agents={agents.data} inline waiting={waitingForPerson || word?.tone === "you"} /> : undefined,
      }}
      teamPane
      rounds={isLead ? marks : undefined}
    />
  );
}
