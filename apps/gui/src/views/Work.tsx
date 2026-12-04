// The team conversation and its route-scoped tool pane share the same Hub resources.

import { useEffect, useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import type { WorkRound } from "@bindings/WorkRound";
import { ProgressStrip, RoundPicker, RunSide, SessionView, TeamPanel, TeamQuestions, headWord, type RoundMark } from "../features/session";
import { activityWord } from "../lib/taskWord";
import { WorkTitleEditor } from "../lib/WorkTitleEditor";
import { NarrowBackButton } from "../shell/BackButton";
import type { ToolControl } from "../state/paneTypes";
import { replaceNavigate } from "../state/router";
import { ErrorBox } from "../ui";
import { WorkRoundEnding } from "./WorkRoundEnding";
import { useWorkPageData, type TeamPaneTarget, type WorkContext } from "./useWorkPageData";
import { DeleteRunDialog } from "./widgets/deleteRun";
import { FileScopeProvider } from "../ui/Prose";
import workStyles from "./Work.module.css";

/** How a round reads in the conversation's separators. */
function marksOf(runs: Run[], places: WorkRound[]): RoundMark[] {
  const byId = new Map(runs.map((run) => [run.id, run]));
  return places.flatMap((place) => {
    const run = byId.get(place.run_id);
    return run ? [{ id: run.id, n: place.round, title: run.title, status: run.status, activity: place.activity, at: run.created_at }] : [];
  });
}

export function WorkView({ context, toolControl, confirmDelete, focusMessageId, focusSegment }: { context: WorkContext; toolControl: ToolControl; confirmDelete?: boolean; focusMessageId?: string; focusSegment?: string }) {
  const workId = context.target.workId!;
  const roundId = context.requestedRound;
  const questionId = context.target.questionId;
  const {
    detail,
    agents,
    rounds,
    runDetail,
    currentRun,
    activity,
    taskActivity,
    tasks,
    places,
    reloadAll,
    renameWork,
    questionLookup,
    waitingForPerson,
  } = useWorkPageData(context, questionId);
  const marks = useMemo(() => marksOf(rounds, places), [rounds, places]);

  useEffect(() => {
    if (questionId && questionLookup === "handled" && !context.waitingForFocus && context.target.agentId) {
      replaceNavigate("s", context.target.agentId, ...(roundId ? ["round", roundId] : []));
    }
  }, [questionId, questionLookup, context.waitingForFocus, context.target.agentId, roundId]);

  const [renaming, setRenaming] = useState(false);
  // `#/work/<id>/<round>/delete` opens the confirmation for the round (a link the person can be sent).
  const [deleting, setDeleting] = useState(false);
  useEffect(() => {
    if (confirmDelete) setDeleting(true);
  }, [confirmDelete]);
  const [toast, setToast] = useState<string | null>(null);
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(null), 3200);
    return () => clearTimeout(timer);
  }, [toast]);

  // Picking a round (or arriving with one in the route) brings its separator into view. Without
  // one in the route the conversation opens at its end, as a conversation does.
  useEffect(() => {
    if (!roundId || (context.target.agentId && context.target.agentId !== detail.data?.work.lead)) return;
    const find = () => document.querySelector(`[data-round="${CSS.escape(roundId)}"]`)?.scrollIntoView({ block: "start", behavior: "smooth" });
    const frame = requestAnimationFrame(find);
    const later = setTimeout(find, 400);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(later);
    };
  }, [roundId, marks.length, context.target.agentId, detail.data?.work.lead]);

  if (!detail.data) {
    return (
      <>
        <div className="topbar">
          <NarrowBackButton />
          <span className="title">{detail.error ? "团队加载失败" : "团队"}</span>
        </div>
        <div className="page">
          <div className="page-inner">{detail.error && <ErrorBox error={detail.error} />}</div>
        </div>
      </>
    );
  }
  const { work } = detail.data;
  const conversation = context.target.agentId ?? work.lead;
  const isLead = conversation === work.lead;
  const identity = agents.data?.find((agent) => agent.id === conversation);
  const historyOnly = identity?.team_work_id !== work.id;
  const title = !isLead ? undefined : renaming ? (
    <WorkTitleEditor
      label="团队名称"
      value={work.title}
      onClose={() => setRenaming(false)}
      onSave={(next) => renameWork(work.id, next, setToast)}
    />
  ) : (
    <button type="button" className="title ca-chat-title name-button" title="点击改名" onClick={() => setRenaming(true)}>
      {work.title}
    </button>
  );

  const runState = currentRun ? headWord(currentRun, activity) : undefined;
  const word = waitingForPerson && (!runState || runState.tone === "act" || runState.tone === "wait")
    ? activityWord("waiting_human")
    : runState;
  const below = (
    <>
      {toast && (
        <div className={workStyles.workToast} role="status">
          {toast}
        </div>
      )}
    </>
  );

  const page = (
    <SessionView
      key={conversation}
      name={conversation}
      toolControl={toolControl}
      questionId={questionId}
      questionRoundId={questionId ? context.requestedRound : undefined}
      focusMessageId={focusMessageId}
      focusSegment={focusSegment}
      startRoundWorkId={isLead && !currentRun && !roundId && !context.waitingForFocus && !context.focusError ? work.id : undefined}
      historyOnly={historyOnly}
      activeRun={isLead ? currentRun : undefined}
      contextRun={runDetail.data}
      onRunStopped={reloadAll}
      head={{
        title,
        loadingTitle: isLead ? work.title : identity?.name,
        state: word,
        below,
        sub: currentRun ? <ProgressStrip run={currentRun} taskActivity={taskActivity} tasks={tasks} agents={agents.data} inline waiting={waitingForPerson || word?.tone === "you"} /> : undefined,
      }}
      teamPane
      rounds={isLead ? marks : undefined}
    />
  );

  return (
    <FileScopeProvider value={isLead && currentRun ? { kind: "run", run: currentRun.id } : null}>
      {page}
      {deleting && currentRun && runDetail.data?.run.id === currentRun.id && (
        <DeleteRunDialog
          detail={runDetail.data}
          onClose={() => {
            setDeleting(false);
            if (confirmDelete) replaceNavigate("work", workId, currentRun.id);
          }}
        />
      )}
    </FileScopeProvider>
  );
}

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
