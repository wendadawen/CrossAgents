// A work group: the conversation with its Leader, plus one column for
// 「这一轮做到哪了」. The header is the Leader's own (SessionView's Header: the Leader's name and
// model, its context ring, 置顶, ⋯), with the group's name as its title (click to rename), the
// round's state word only while it is 在做 / 等你 / 失败, and in ⋯ only 看改动 beside the Leader's
// 中断 / 停止 (no 名片 / 终端恢复 / 提交图: those are the Leader's own, on its session page;
// the Leader's name under the title opens that page). 设置 lives in the side; delete is only the `/delete` route. Beside the conversation sits the selected round's side
// (RunSide.tsx); a phone gets the progress under the title, in the header, and it opens the same side.

import { useEffect, useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import { api, errorText } from "../api";
import { ErrorBox, FileScopeProvider, time, useAgents } from "../components";
import { useHubData } from "../hub";
import { waitingInRun } from "../notices";
import { openTool } from "../panes";
import { useQuestions } from "../questions";
import { ChipMenu, type MenuItem } from "../menu";
import { navigate } from "../App";
import { DeleteRunDialog } from "../deleteRun";
import { replaceNavigate } from "../router";
import { NarrowBackButton } from "../shell/BackButton";
import { WorkTitleEditor } from "../lib/WorkTitleEditor";
import { WORK_RENAMED_TOAST } from "../lib/workTitle";
import { pinKey } from "../lib/pins";
import { Ending, useRun } from "./Run";
import { ProgressStrip, RunNeeds, RunSide, StopRunButton, headWord, runWord, stClass } from "./RunSide";
import { SessionView, type HeaderMenuItem, type RoundMark } from "./Session";
import "../work.css";

/** How a round reads in the conversation's separators. */
function marksOf(runs: Run[]): RoundMark[] {
  return runs.map((run, i) => ({ id: run.id, n: i + 1, title: run.title, status: run.status, at: run.created_at }));
}

/**
 * 第 N 轮 ⌄ at the top of the side: every round one item (its state word and its title), the
 * deleted ones listed under them; picking one moves the conversation to it.
 */
function RoundPicker({ workId, rounds, selected, deleted }: { workId: string; rounds: Run[]; selected?: Run; deleted: { id: string; title: string; at: string }[] }) {
  if (!selected) return null;
  const n = rounds.findIndex((r) => r.id === selected.id) + 1;
  const items: MenuItem[] = [
    ...rounds
      .map((run, i): MenuItem => {
        const word = runWord(run);
        return {
          kind: "item",
          key: run.id,
          label: (
            <span className="ca-round-item">
              <span>第 {i + 1} 轮</span>
              <span className={`v3-st ${stClass(word.tone)}`}>{word.word}</span>
            </span>
          ),
          sub: run.title,
          subDir: "ltr",
          searchText: run.title,
          on: run.id === selected.id,
          onPick: () => navigate("work", workId, run.id),
        };
      })
      .reverse(),
    ...(deleted.length ? [{ kind: "header", key: "h-deleted", label: "已删除" } satisfies MenuItem] : []),
    ...deleted.map(
      (d): MenuItem => ({
        kind: "item",
        key: `deleted-${d.id}`,
        label: d.title,
        sub: `删除于 ${time(d.at)}`,
        subDir: "ltr",
        disabled: true,
        onPick: () => {},
      }),
    ),
  ];
  return (
    <ChipMenu
      className="ca-round-pick"
      menuClassName="ca-round-menu"
      label={
        <>
          第 {n} 轮
          {rounds.length > 1 && <span className="ca-round-of"> / {rounds.length}</span>}
        </>
      }
      title="这个团队的每一轮"
      items={items}
    />
  );
}

export function WorkView({ workId, roundId, selectedTask, confirmDelete }: { workId: string; roundId?: string; selectedTask?: string; confirmDelete?: boolean }) {
  const detail = useHubData(
    () => api.getWork(workId),
    [workId],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const agents = useAgents();
  const questions = useQuestions();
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
  const rounds = useMemo(() => (detail.data?.runs ?? []).slice().sort((a, b) => a.created_at.localeCompare(b.created_at)), [detail.data]);
  const marks = useMemo(() => marksOf(rounds), [rounds]);
  const selected = rounds.find((r) => r.id === roundId) ?? rounds[rounds.length - 1];
  const runDetail = useRun(selected?.id ?? "");

  // Picking a round (or arriving with one in the route) brings its separator into view. Without
  // one in the route the conversation opens at its end, as a conversation does.
  useEffect(() => {
    if (!roundId) return;
    const find = () => document.getElementById(`round-${roundId}`)?.scrollIntoView({ block: "start", behavior: "smooth" });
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
  const { work, history } = detail.data;
  const deleted = history
    .filter((h) => h.deleted)
    .map((h) => ({ id: h.run_id, title: h.title, at: h.ended_at ?? h.created_at }))
    .sort((a, b) => b.at.localeCompare(a.at));
  const currentRun = runDetail.data?.run ?? selected;
  const tasks = runDetail.data?.tasks ?? [];
  // Only what needs a hand counts as 等你; a notice (a run_finish summary) does not.
  const asks = currentRun ? waitingInRun(questions.data?.items ?? [], currentRun) : [];
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  const reloadAll = () => {
    detail.reload();
    runDetail.reload();
  };

  const menu: HeaderMenuItem[] = [
    ...(currentRun && !currentRun.in_place ? [{ key: "graph", label: "看改动", sub: "在右侧看这一轮的分支和提交", icon: "branch" as const, onPick: () => openTool("graph") }] : []),
  ];

  const title = renaming ? (
    <WorkTitleEditor
      className="ca-work-title-input"
      label="团队名称"
      value={work.title}
      onCancel={() => setRenaming(false)}
      onSave={(next) => {
        setRenaming(false);
        api.renameWork(work.id, next).then(
          () => {
            detail.reload();
            setToast(WORK_RENAMED_TOAST);
          },
          (err) => setToast(errorText(err)),
        );
      }}
    />
  ) : (
    <button type="button" className="title ca-chat-title ca-work-title-btn" title="点击改名" onClick={() => setRenaming(true)}>
      {work.title}
    </button>
  );

  const word = currentRun ? headWord(currentRun, tasks) : undefined;
  const below = (
    <>
      {toast && (
        <div className="work-toast" role="status">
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

  // The round's number is its place in the group (marksOf): the line names it.
  const roundNo = currentRun ? rounds.findIndex((r) => r.id === currentRun.id) + 1 : 0;
  // Only the closing line (the Leader wrapping up) stands under the conversation; a finished round
  // shows nothing there (one that awaits a merge is in 「等你」 on the list).
  const bottom =
    currentRun && currentRun.status === "running" && allEnded ? (
      <Ending key={currentRun.id} run={currentRun} closing onDone={reloadAll} title={`第 ${roundNo} 轮在收尾`} />
    ) : undefined;

  const picker = <RoundPicker workId={workId} rounds={rounds} selected={selected} deleted={deleted} />;
  // No round yet: nothing to show beside the conversation, so it is a conversation like any other.
  const side = currentRun ? <RunSide run={currentRun} tasks={tasks} agents={agents.data} asks={asks} picker={picker} selectedTask={selectedTask} /> : undefined;

  const page = (
    <SessionView
      key={work.lead}
      name={work.lead}
      head={{
        title,
        loadingTitle: work.title,
        state: word,
        pin: pinKey.work(work.id),
        actions: currentRun ? <StopRunButton run={currentRun} compact onStopped={reloadAll} onError={setToast} /> : undefined,
        menu,
        below,
        sub: currentRun ? <ProgressStrip run={currentRun} tasks={tasks} agents={agents.data} inline waiting={asks.length > 0} /> : undefined,
      }}
      top={top}
      bottom={bottom}
      side={side}
      sideLabel="这一轮"
      rounds={marks}
    />
  );

  if (!currentRun) return page;
  return (
    <FileScopeProvider value={{ kind: "run", run: currentRun.id }}>
      {page}
      {deleting && runDetail.data && (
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
