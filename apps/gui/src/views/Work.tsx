// A work group (docs/design/v4 §2.1): the conversation with its Leader, plus one column for
// 「这一轮做到哪了」. The header is the Leader's own (SessionView's Header: the Leader's name and
// model, its context ring, 置顶, ⋯), with the group's name as its title (click to rename), the
// round's state word only while it is 在做 / 等你 / 失败, and the group's few doors in ⋯: 设置
// (计划 / 合并), 改名, 看改动, 删除这一轮. Beside the conversation sits the selected round's side
// (RunSide.tsx); a phone gets the progress under the title, in the header, and it opens the same side.

import { useEffect, useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import { api, errorText } from "../api";
import { ErrorBox, FileScopeProvider, time, useAgents } from "../components";
import { DeleteRunDialog } from "../deleteRun";
import { useHubData } from "../hub";
import { openInRun } from "../notices";
import { openTool } from "../panes";
import { useQuestions } from "../questions";
import { ChipMenu, type MenuItem } from "../menu";
import { navigate } from "../App";
import { NarrowBackButton } from "../shell/BackButton";
import { WorkTitleEditor } from "../lib/WorkTitleEditor";
import { WORK_RENAMED_TOAST } from "../lib/workTitle";
import { roundEndTitle } from "../lib/endingBanner";
import { pinKey } from "../lib/pins";
import { Ending, useRun } from "./Run";
import { ProgressStrip, RunNeeds, RunSide, WorkSettingsPanel, headWord, runWord, stClass } from "./RunSide";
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
      title="这个工作组的每一轮"
      items={items}
    />
  );
}

export function WorkView({ workId, roundId, selectedTask }: { workId: string; roundId?: string; selectedTask?: string }) {
  const detail = useHubData(
    () => api.getWork(workId),
    [workId],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const agents = useAgents();
  const questions = useQuestions();
  const [deleting, setDeleting] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [settings, setSettings] = useState(false);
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
          <span className="title">{detail.error ? "工作组加载失败" : "工作组"}</span>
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
  const asks = currentRun ? openInRun(questions.data?.items ?? [], currentRun) : [];
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  const isLastRound = !!selected && rounds[rounds.length - 1]?.id === selected.id;
  const activeRun = !!currentRun && ["planning", "awaiting_approval", "running", "paused"].includes(currentRun.status);
  const reloadAll = () => {
    detail.reload();
    runDetail.reload();
  };

  const menu: HeaderMenuItem[] = [
    ...(currentRun ? [{ key: "settings", label: "设置", sub: "计划和合并：手动还是自动", icon: "sliders" as const, onPick: () => setSettings(true) }] : []),
    { key: "rename", label: "改名", onPick: () => setRenaming(true) },
    ...(currentRun && !currentRun.in_place ? [{ key: "graph", label: "看改动", sub: "在右侧看这一轮的分支和提交", icon: "branch" as const, onPick: () => openTool("graph") }] : []),
    ...(currentRun && isLastRound
      ? [
          {
            key: "delete",
            label: activeRun ? "取消并删除这一轮" : "删除这一轮",
            sub: activeRun ? "先取消，再删除这一轮" : "删除这一轮、它的任务和工作区",
            icon: "close" as const,
            danger: true,
            onPick: () => setDeleting(true),
          },
        ]
      : []),
  ];

  const title = renaming ? (
    <WorkTitleEditor
      className="ca-work-title-input"
      label="工作组名称"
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
  const bottom =
    currentRun && (currentRun.status === "completed" || (currentRun.status === "running" && allEnded)) ? (
      <Ending key={currentRun.id} run={currentRun} closing={currentRun.status === "running"} onDone={reloadAll} title={roundEndTitle(roundNo, currentRun.status === "running")} foldable />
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
      {settings && <WorkSettingsPanel key={currentRun.id} run={currentRun} onClose={() => setSettings(false)} onDone={reloadAll} />}
      {deleting && runDetail.data && (
        <DeleteRunDialog
          detail={runDetail.data}
          onClose={() => {
            setDeleting(false);
            reloadAll();
          }}
        />
      )}
    </FileScopeProvider>
  );
}
