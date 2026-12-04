import { useEffect, useRef, useState, type ReactNode } from "react";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { RunDetail } from "@bindings/RunDetail";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { TaskDetail } from "./RunSideTaskDetail";
import { planWaitsForPerson } from "../../lib/policy";
import { PlanDock } from "./PlanDock";
import { ApplyButton } from "./ApplyButton";
import { Avatar } from "../../ui/Avatar";
import { ErrorBox, Icon } from "../../ui";
import { displayName, firstSentence } from "../../lib/text";
import { HumanItemCard } from "../../ui/HumanItemCard";
import { canReset, isExhausted, isWaitingForUser } from "../../lib/continuation";
import { stClass, type Word } from "../../lib/taskWord";
import { RailSection } from "./RailSection";
import { RoundSettings } from "./RoundSettings";
import { linesOf, roundProgress, runWord, terminalRunNote } from "./runModel";
import { useSideSlot } from "./sessionContext";
import type { Line } from "./types";
import workTasks from "../../ui/WorkTasks.module.css";
import workStyles from "./WorkSide.module.css";

const SEGMENT_TONE: Record<Word["tone"], string> = {
  wait: "",
  act: workStyles.toneAct,
  check: workStyles.toneCheck,
  back: workStyles.toneBack,
  ok: workStyles.toneOk,
  you: workStyles.toneYou,
  off: workStyles.toneOff,
};

function StateWordV3({ word }: { word: Word }) {
  return (
    <span className={`v3-st ${stClass(word.tone)}`} title={word.detail}>
      {word.word}
    </span>
  );
}

/** One row of flexible segments. The header button uses non-interactive copies. */
function ProgressSegments({ lines, linked = false }: { lines: Line[]; linked?: boolean }) {
  if (!lines.length) return null;
  return (
    <span
      className={workStyles.progressSegments}
      aria-hidden={linked ? undefined : true}
    >
      {lines.map((line) => {
        const className = `${workStyles.progressSegment} ${SEGMENT_TONE[line.word.tone]}`.trim();
        const label = `${line.title}：${line.word.word}`;
        return linked && line.href ? (
          <a key={line.key} className={className} href={line.href} title={label} aria-label={label} />
        ) : (
          <span key={line.key} className={className} title={linked ? label : undefined} />
        );
      })}
    </span>
  );
}

function ProgressCount({ progress }: { progress: ReturnType<typeof roundProgress> }) {
  return (
    <span className={workStyles.progressCount} aria-label={`完成 ${progress.done} 个，共 ${progress.total} 个`}>
      {progress.label}
    </span>
  );
}

function Progress({
  run,
  word,
  tasks,
  lines,
  picker,
}: {
  run: Run;
  word: Word;
  tasks: Task[];
  lines: Line[];
  picker?: ReactNode;
}) {
  const progress = roundProgress(tasks, run.plan.length);
  const note = terminalRunNote(run);
  const statusWord = note ? { ...word, detail: note } : word;
  // A real failure/cancellation reason is available in the collapsible body as well as the tooltip.
  const reason = note && run.note && note === run.note ? note : undefined;
  return (
    <div className={workStyles.workProg}>
      {picker && <div className={workStyles.workProgTop}>{picker}</div>}
      <RailSection
        id="run-progress"
        title={<StateWordV3 word={statusWord} />}
        aside={progress.label && <ProgressCount progress={progress} />}
        defaultOpen
        compact
      >
        <ProgressSegments lines={lines} linked />
        {reason && <p className={workStyles.progressReason} title={reason}>{firstSentence(reason)}</p>}
      </RailSection>
    </div>
  );
}

function TaskLines({ lines, selected, narrow }: { lines: Line[]; selected?: string; narrow: boolean }) {
  if (!lines.length) return null;
  const listCls = `${workTasks.tasks} ${narrow ? workTasks.tasksNarrow : workTasks.tasksInRail}`;
  const itemCls = `${workTasks.task} ${narrow ? workTasks.taskNarrow : ""}`.trim();
  return (
    <ul className={listCls} aria-label="任务">
      {lines.map((l) => {
        const body = (
          <>
            <span className={workTasks.taskName}>{l.title}</span>
            {l.who && (
              <span className={workTasks.taskWho}>
                <Avatar agent={l.who} size={16} />
                <span className={workTasks.taskWhoName}>{displayName(l.who)}</span>
              </span>
            )}
            <span className={`v3-st ${stClass(l.word.tone)}`}>{l.word.word}</span>
          </>
        );
        return (
          <li key={l.key}>
            {l.href ? (
              <a
                className={`${itemCls} ${selected === l.key ? workTasks.taskOn : ""}`.trim()}
                href={l.href}
                title={l.tip}
                aria-current={selected === l.key ? "true" : undefined}
              >
                {body}
              </a>
            ) : (
              <span className={itemCls} title={l.tip}>
                {body}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function LeaderStopped({ run, onContinue }: { run: Run; onContinue: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  if (!isExhausted(run) || !canReset(run)) return null;
  async function carryOn() {
    setBusy(true);
    setError(undefined);
    try {
      await onContinue();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className={`v3-ask ${workStyles.workStopped}`}>
      <div className="q">
        <b>Leader 停下了</b>
        <span title={error ?? run.continuation?.next_step ?? undefined}>
          {error ?? "当前执行尚未完成，Leader 已暂停推进"}
        </span>
      </div>
      <button type="button" className="v3-btn primary" disabled={busy} onClick={() => void carryOn()}>
        继续
      </button>
    </div>
  );
}

export function ContextQuestions({ items, agents, questionId, error, onAnswer, onDismiss }: {
  items: HumanItem[];
  agents?: Agent[];
  questionId?: string;
  error?: string;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const area = useRef<HTMLDivElement>(null);
  const found = items.some((item) => item.id === questionId);
  useEffect(() => {
    if (!questionId || !found) return;
    const card = area.current?.querySelector<HTMLElement>(`[data-context-question="${CSS.escape(questionId)}"]`);
    if (!card) return;
    card.scrollIntoView({ block: "nearest" });
    card.focus({ preventScroll: true });
  }, [questionId, found]);
  if (!items.length && !error) return null;
  return (
    <div className={workStyles.contextQuestions} ref={area}>
      {items.map((item) => (
        <div key={item.id} data-context-question={item.id} tabIndex={-1}>
          <HumanItemCard item={item} agent={agents?.find((agent) => agent.id === item.from)} variant={item.status === "defaulted" ? "question" : "inline"} onAnswer={onAnswer} onDismiss={onDismiss} />
        </div>
      ))}
      {error && <ErrorBox error={error} />}
    </div>
  );
}

function RunNeedsView({
  run,
  asks,
  agents,
  questionId,
  questionError,
  onPlanDone,
  ending,
  onContinue,
  onAnswer,
  onDismiss,
}: {
  run: Run;
  asks: HumanItem[];
  agents?: Agent[];
  questionId?: string;
  questionError?: string;
  onPlanDone: () => void;
  ending?: ReactNode;
  onContinue: () => Promise<void>;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const { reply } = useSideSlot();
  const paused = run.status === "paused";
  const allowApply = !["cancelled", "failed"].includes(run.status);
  return (
    <section className={`${workStyles.workNeeds} ${workStyles.workNeedsSide}`} aria-label="等你">
      <h3>等你</h3>
      <div className={workStyles.workNeedsBody}>
        {run.status === "awaiting_approval" && planWaitsForPerson(run) && <PlanDock run={run} onDone={onPlanDone} onReply={reply} placement="context" />}
        {paused && (
          <div className="v3-ask">
            <div className="q">
              <b>已暂停</b>
              <span title={run.note ?? undefined}>{firstSentence(run.note ?? "等你决定")}</span>
            </div>
          </div>
        )}
        {isWaitingForUser(run) && (
          <div className="v3-ask">
            <div className="q">
              <b>等待指令</b>
              <span title={run.continuation?.next_step}>{firstSentence(run.continuation?.next_step ?? "等待你的进一步指令")}</span>
            </div>
          </div>
        )}
        <LeaderStopped run={run} onContinue={onContinue} />
        <ContextQuestions items={asks} agents={agents} questionId={questionId} error={questionError} onAnswer={onAnswer} onDismiss={onDismiss} />
        {ending}
        {allowApply && <ApplyButton run={run} />}
      </div>
    </section>
  );
}

/** The round's side: progress, what waits on the person, tasks, settings, and team panel. */
export function RunSideView({
  run,
  tasks,
  tasksLoading,
  activity,
  taskActivity,
  agents,
  asks,
  picker,
  ending,
  selectedTask,
  detail,
  agentId,
  questionId,
  questionError,
  onPlanDone,
  teamPanel,
  onContinue,
  onSavePolicy,
  onAnswer,
  onDismiss,
}: {
  run: Run;
  tasks: Task[];
  tasksLoading: boolean;
  activity?: ExecutionActivity;
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  ending?: ReactNode;
  selectedTask?: string;
  detail: { data?: RunDetail; error?: string };
  agentId?: string;
  questionId?: string;
  questionError?: string;
  onPlanDone: () => void;
  teamPanel: ReactNode;
  onContinue: () => Promise<void>;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const { narrow } = useSideSlot();
  const lines = linesOf(run, tasks, agents, taskActivity, agentId);
  const word = runWord(run, activity);
  const approvingPlan = !tasks.length && run.status === "awaiting_approval" && planWaitsForPerson(run);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;

  return (
    <div className={`${workStyles.workSide} ${narrow ? "" : workStyles.workSideInRail}`.trim()}>
      <Progress
        run={run}
        word={word}
        tasks={tasks}
        lines={lines}
        picker={picker}
      />
      {detail.error && !selectedTask && <ErrorBox error={detail.error} />}
      <RunNeedsView
        ending={ending}
        run={run}
        asks={asks}
        agents={agents}
        questionId={questionId}
        questionError={questionError}
        onPlanDone={onPlanDone}
        onContinue={onContinue}
        onAnswer={onAnswer}
        onDismiss={onDismiss}
      />
      {selectedTask && <TaskDetail key={selectedTask} taskId={selectedTask} detail={detail} agents={agents} />}
      {!approvingPlan && <RailSection id="run-tasks" title="任务" aside={lines.length > 0 ? `${lines.length} 个` : undefined} defaultOpen>
        {lines.length > 0 ? (
          <TaskLines lines={lines} selected={selected} narrow={narrow} />
        ) : (
          <p className={workStyles.workEmpty}>{tasksLoading ? "加载中…" : run.status === "planning" && activity === "working" ? "Leader 正在拆解计划，暂未生成任务" : "暂无任务"}</p>
        )}
      </RailSection>}
      <RoundSettings run={run} onSavePolicy={onSavePolicy} />
      {teamPanel}
    </div>
  );
}

/** Narrow progress strip under the header that toggles the RunSide drawer. */
export function ProgressStrip({
  run,
  tasks,
  taskActivity,
  agents,
  inline = false,
  waiting = false,
}: {
  run: Run;
  tasks: Task[];
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  agents?: Agent[];
  inline?: boolean;
  waiting?: boolean;
}) {
  const { narrow, open, toggle } = useSideSlot();
  if (!narrow) return null;
  const lines = linesOf(run, tasks, agents, taskActivity);
  const progress = roundProgress(tasks, run.plan.length);
  const you = waiting || lines.some((line) => line.word.tone === "you");
  const label = `${progress.label ?? "进度"}${you ? " · 等你" : ""}`;
  return (
    <button
      type="button"
      className={`${workStyles.workStrip} ${inline ? workStyles.workStripInline : ""}`.trim()}
      onClick={toggle}
      aria-expanded={open}
      aria-label={`${open ? "收起上下文" : "上下文"} · ${label}`}
      title={label}
    >
      <ProgressSegments lines={lines} />
      {progress.label ? <ProgressCount progress={progress} /> : <span>进度</span>}
      {you && <span className={workStyles.workStripYou} aria-hidden="true" />}
      <Icon name="chevron" size={inline ? 12 : 14} />
    </button>
  );
}
