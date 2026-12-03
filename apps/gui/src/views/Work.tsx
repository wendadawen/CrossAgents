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
import { useWorkPageData } from "./useWorkPageData";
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

export function WorkView({ workId, roundId, selectedTask, confirmDelete }: { workId: string; roundId?: string; selectedTask?: string; confirmDelete?: boolean }) {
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
  } = useWorkPageData({ workId, roundId });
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
    if (!roundId) return;
    const find = () => document.querySelector(`[data-round="${CSS.escape(roundId)}"]`)?.scrollIntoView({ block: "start", behavior: "smooth" });
    const frame = requestAnimationFrame(find);
    const later = setTimeout(find, 400);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(later);
    };
  }, [roundId, marks.length]);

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
  const leadIdentity = agents.data?.find((agent) => agent.id === work.lead);
  const historyOnly = leadIdentity !== undefined && leadIdentity.team_work_id !== work.id;


  const menu: HeaderMenuItem[] = [
    ...(currentRun && isVersionedRun(currentRun) ? [{ key: "graph", label: "看改动", sub: "在右侧查看当前分支与提交", icon: "branch" as const, onPick: () => openTool("graph") }] : []),
  ];

  const title = renaming ? (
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
    currentRun && currentRun.status === "running" && activity === "working" && allEnded ? (
      <Ending key={currentRun.id} run={currentRun} closing onDone={reloadAll} title={`第 ${roundNo} 轮在收尾`} />
    ) : undefined;

  const picker = <RoundPicker workId={workId} rounds={rounds} places={places} selected={selected} deleted={deleted} />;
  // No round yet: nothing to show beside the conversation, so it is a conversation like any other.
  const side = currentRun ? <RunSide run={currentRun} activity={activity} taskActivity={taskActivity} tasks={tasks} agents={agents.data} asks={asks} picker={picker} selectedTask={selectedTask} /> : (
    <TeamPanel workId={work.id} team={work.team} repo={work.repo} lead={work.lead} agents={agents.data} resetKey={work.id} />
  );

  const page = (
    <SessionView
      key={work.lead}
      name={work.lead}
      startRoundWorkId={!currentRun ? work.id : undefined}
      historyOnly={historyOnly}
      activeRun={currentRun}
      onRunStopped={reloadAll}
      head={{
        title,
        loadingTitle: work.title,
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
      rounds={marks}
    />
  );

  if (!currentRun) return page;
  return (
    <FileScopeProvider value={{ kind: "run", run: currentRun.id }}>
      {page}
      {deleting && runDetail.data?.run.id === currentRun.id && (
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
