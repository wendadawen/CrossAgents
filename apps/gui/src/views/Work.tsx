// A work group: the conversation with its Leader, plus one column for 「执行进度」.

import { useEffect, useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import type { WorkRound } from "@bindings/WorkRound";
import { ProgressStrip, RoundPicker, RunNeeds, RunSide, SessionView, TeamPanel, headWord, type HeaderMenuItem, type RoundMark } from "../features/session";
import { pinKey } from "../lib/pins";
import { WorkTitleEditor } from "../lib/WorkTitleEditor";
import { NarrowBackButton } from "../shell/BackButton";
import { openTool } from "../state/panes";
import { replaceNavigate } from "../state/router";
import { ErrorBox } from "../ui";
import { Ending } from "./Run";
import { useWorkPageData, type WorkContext } from "./useWorkPageData";
import { DeleteRunDialog } from "./widgets/deleteRun";
import { FileScopeProvider } from "../ui/Prose";
import workStyles from "./Work.module.css";
import { isVersionedRun } from "../lib/runMode.ts";

/** How a round reads in the conversation's separators. */
function marksOf(runs: Run[], places: WorkRound[]): RoundMark[] {
  const byId = new Map(runs.map((run) => [run.id, run]));
  return places.flatMap((place) => {
    const run = byId.get(place.run_id);
    return run ? [{ id: run.id, n: place.round, title: run.title, status: run.status, activity: place.activity, at: run.created_at }] : [];
  });
}

export function WorkView({ context, selectedTask, confirmDelete, questionId, focusMessageId, focusSegment }: { context: WorkContext; selectedTask?: string; confirmDelete?: boolean; questionId?: string; focusMessageId?: string; focusSegment?: string }) {
  const workId = context.target.workId!;
  const roundId = context.requestedRound;
  const {
    detail,
    agents,
    rounds,
    selected,
    runDetail,
    currentRun,
    activity,
    taskActivity,
    tasks,
    asks,
    allEnded,
    places,
    deleted,
    roundNo,
    reloadAll,
    renameWork,
  } = useWorkPageData(context);
  const marks = useMemo(() => marksOf(rounds, places), [rounds, places]);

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

  const menu: HeaderMenuItem[] = [
    ...(isLead && currentRun && isVersionedRun(currentRun) ? [{ key: "graph", label: "看改动", sub: "在右侧查看当前分支与提交", icon: "branch" as const, onPick: () => openTool("graph") }] : []),
  ];

  const title = !isLead ? undefined : renaming ? (
    <WorkTitleEditor
      className={workStyles.workTitleInput}
      label="团队名称"
      value={work.title}
      onCancel={() => setRenaming(false)}
      onSave={(next) => {
        setRenaming(false);
        renameWork(work.id, next, setToast);
      }}
    />
  ) : (
    <button type="button" className={`title ca-chat-title ${workStyles.workTitleBtn}`} title="点击改名" onClick={() => setRenaming(true)}>
      {work.title}
    </button>
  );

  const word = currentRun ? headWord(currentRun, activity) : undefined;
  const below = (
    <>
      {toast && (
        <div className={workStyles.workToast} role="status">
          {toast}
        </div>
      )}
    </>
  );

  // With no side beside the conversation, what needs the person stands above it.
  const top = currentRun ? (
    <div className="run-head">
      <RunNeeds run={currentRun} asks={asks} agents={agents.data} place="top" />
      <ErrorBox error={runDetail.error} />
    </div>
  ) : null;

  // Only the closing line (the Leader wrapping up) stands under the conversation; a finished round
  // shows nothing there (one that awaits a merge is in 「等你」 on the list).
  const bottom =
    isLead && currentRun && currentRun.status === "running" && activity === "working" && allEnded ? (
      <Ending key={currentRun.id} run={currentRun} closing onDone={reloadAll} title={`第 ${roundNo} 轮在收尾`} />
    ) : undefined;

  const picker = <RoundPicker workId={workId} agentId={context.target.agentId} rounds={rounds} places={places} selected={selected} deleted={deleted} />;
  // No round yet: nothing to show beside the conversation, so it is a conversation like any other.
  const side = context.waitingForFocus ? (
    <span className="muted">加载中…</span>
  ) : context.focusError ? (
    <ErrorBox error={context.focusError} />
  ) : roundId && !currentRun ? (
    <ErrorBox error="本轮不存在或已删除" />
  ) : currentRun ? (
    <RunSide run={currentRun} activity={activity} taskActivity={taskActivity} tasks={tasks} tasksLoading={!runDetail.data && !runDetail.error} agents={agents.data} asks={asks} picker={picker} selectedTask={selectedTask} />
  ) : (
    <TeamPanel workId={work.id} team={work.team} repo={work.repo} lead={work.lead} agents={agents.data} resetKey={work.id} />
  );

  const page = (
    <SessionView
      key={conversation}
      name={conversation}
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
        pin: pinKey.work(work.id),
        menu,
        below,
        sub: currentRun ? <ProgressStrip run={currentRun} taskActivity={taskActivity} tasks={tasks} agents={agents.data} inline waiting={asks.length > 0} /> : undefined,
      }}
      top={top}
      bottom={bottom}
      side={side}
      sideLabel="执行进度"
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
