// A work group (docs/tasks/G1.md §3.5), drawn after docs/design/v3 (v3-d-work*.png,
// v3-p-work.png): one continuous conversation with its lead, and the rounds — runs — it has had
// so far. The header keeps only 返回, the title (click to rename), one state word, 设置 and ⋯.
// Beside the conversation sits the selected round's side (RunSide.tsx): the round picker and its
// progress, what needs the person, the tasks, the facts. A phone gets the progress as a strip
// under the header that opens the same side as a sheet.

import { useEffect, useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import { api, errorText } from "../api";
import { ErrorBox, FileScopeProvider, Icon, time, useAgents } from "../components";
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
import { Ending, useRun } from "./Run";
import { MoreMenu, ProgressStrip, RunNeeds, RunPanels, RunSide, SettingsButton, StateWordV3, runWord, stClass, usd, type MoreItem, type PanelKey } from "./RunSide";
import { SessionView, type RoundMark } from "./Session";
import "../work.css";

/** How a round reads in the conversation's separators. */
function marksOf(runs: Run[]): RoundMark[] {
  return runs.map((run, i) => ({ id: run.id, n: i + 1, title: run.title, status: run.status, at: run.created_at }));
}

/** What a round left behind, for its row's sub-line: checks and spend, in words. */
function roundSub(run: Run, cost: number | null | undefined): string {
  const checks = run.checks.length ? `检查 ${run.checks.filter((c) => c.passed).length}/${run.checks.length}` : "";
  return [run.title, checks, cost != null ? usd(cost) : ""].filter(Boolean).join("，");
}

/**
 * 第 N 轮 ⌄ at the top of the side: every round one item (its state word, its title, what it
 * spent), the deleted ones listed under them; picking one moves the conversation to it.
 */
function RoundPicker({
  workId,
  rounds,
  selected,
  costs,
  deleted,
}: {
  workId: string;
  rounds: Run[];
  selected?: Run;
  costs: Record<string, number | null>;
  deleted: { id: string; title: string; at: string }[];
}) {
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
          sub: roundSub(run, costs[run.id]),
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

export function WorkView({ workId, roundId }: { workId: string; roundId?: string }) {
  const detail = useHubData(
    () => api.getWork(workId),
    [workId],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const agents = useAgents();
  const questions = useQuestions();
  const [deleting, setDeleting] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [panel, setPanel] = useState<PanelKey | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(null), 3200);
    return () => clearTimeout(timer);
  }, [toast]);
  const rounds = useMemo(() => (detail.data?.runs ?? []).slice().sort((a, b) => a.created_at.localeCompare(b.created_at)), [detail.data]);
  const marks = useMemo(() => marksOf(rounds), [rounds]);
  const ids = rounds.map((r) => r.id).join(",");
  // What each round spent; a hub that cannot answer leaves the round without a figure.
  const costs = useHubData(
    async () => {
      if (!rounds.length) return {} as Record<string, number | null>;
      const answers = await Promise.all(rounds.map((r) => api.runCost(r.id).then((c) => c.cost_usd, () => null)));
      return Object.fromEntries(rounds.map((r, i) => [r.id, answers[i]])) as Record<string, number | null>;
    },
    [ids],
    () => false,
  );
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
        <div className="topbar ca-work-hdr">
          <NarrowBackButton />
          <h1 className="ca-work-title">{detail.error ? "工作组加载失败" : "工作组"}</h1>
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
  const startRename = () => setRenaming(true);

  const more: MoreItem[] = [
    ...(currentRun ? [{ key: "settings", label: "本轮设置", phone: true, onPick: () => setPanel("settings") }] : []),
    { key: "rename", label: "改名", onPick: startRename },
    ...(currentRun
      ? [
          { key: "details", label: "详情", title: "分支、目录、笔记、问题和追溯", onPick: () => setPanel("details") },
          { key: "members", label: "成员", title: "谁做了哪个任务、交接和时间线", onPick: () => setPanel("members") },
          { key: "cost", label: "花费明细", onPick: () => setPanel("cost") },
        ]
      : []),
    ...(currentRun && !currentRun.in_place ? [{ key: "graph", label: "提交图", title: "在右侧工具列看这一轮的分支和提交", onPick: () => openTool("graph") }] : []),
    { key: "lead", label: "主导的会话", title: "主导：负责把需求拆成计划、派给成员、验收结果", onPick: () => navigate("s", work.lead) },
    { key: "guide", label: "怎么用", onPick: () => setPanel("guide") },
    ...(currentRun && isLastRound
      ? [
          { key: "sep", sep: true as const },
          {
            key: "delete",
            label: activeRun ? "取消并删除这一轮" : "删除这一轮",
            title: activeRun ? "先取消，再删除这一轮" : "删除这一轮、它的任务和工作区",
            danger: true,
            onPick: () => setDeleting(true),
          },
        ]
      : []),
  ];

  const header = (
    <>
      <div className="topbar ca-work-hdr">
        <NarrowBackButton />
        <div className="ca-work-hdr-main">
        {renaming ? (
          <WorkTitleEditor
            className="ca-work-title-input"
            label="工作组名称"
            value={work.title}
            onCancel={() => setRenaming(false)}
            onSave={(title) => {
              setRenaming(false);
              api.renameWork(work.id, title).then(
                () => {
                  detail.reload();
                  setToast(WORK_RENAMED_TOAST);
                },
                (err) => setToast(errorText(err)),
              );
            }}
          />
        ) : (
          <h1 className="ca-work-title">
            <button type="button" className="ca-work-title-btn" title="点击改名" onClick={startRename}>
              {work.title}
            </button>
          </h1>
        )}
        {currentRun && <StateWordV3 word={runWord(currentRun, tasks)} className="ca-work-hdr-st" />}
        </div>
        {currentRun && <SettingsButton onClick={() => setPanel("settings")} />}
        <MoreMenu items={more} />
      </div>
      {currentRun && <ProgressStrip run={currentRun} tasks={tasks} agents={agents.data} />}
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
      <Ending
        key={currentRun.id}
        run={currentRun}
        closing={currentRun.status === "running"}
        onDone={reloadAll}
        title={roundEndTitle(roundNo, currentRun.status === "running")}
        foldable
      />
    ) : undefined;

  const picker = <RoundPicker workId={workId} rounds={rounds} selected={selected} costs={costs.data ?? {}} deleted={deleted} />;
  const side = currentRun ? (
    <RunSide run={currentRun} tasks={tasks} agents={agents.data} asks={asks} picker={picker} onPanel={setPanel} />
  ) : (
    <div className="ca-work-side">
      <div className="ca-work-prog">
        <span className="ca-work-empty">
          <Icon name="chat" size={14} /> 在对话里提需求，开始第一轮
        </span>
      </div>
    </div>
  );

  const page = (
    <SessionView key={work.lead} name={work.lead} header={header} top={top} bottom={bottom} side={side} sideLabel="进度" rounds={marks} />
  );

  const panels = <RunPanels panel={panel} onClose={() => setPanel(null)} run={currentRun} tasks={tasks} agents={agents.data} onDone={reloadAll} />;
  if (!currentRun)
    return (
      <>
        {page}
        {panels}
      </>
    );
  return (
    <FileScopeProvider value={{ kind: "run", run: currentRun.id }}>
      {page}
      {panels}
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
