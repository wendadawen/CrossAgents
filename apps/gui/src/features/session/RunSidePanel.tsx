import { useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApplyButton } from "../../apply";
import { Avatar } from "../../components";
import { Icon } from "../../ui";
import { displayName, firstSentence } from "../../lib/text";
import { InlineNeeds } from "../../inlineask";
import { canReset, isExhausted } from "../../lib/continuation";
import { stClass, type Word } from "../../lib/taskWord";
import { RailSection } from "./RailSection";
import { RoundSettings } from "./RoundSettings";
import { linesOf, runWord, summarizeRunDiff, terminalRunNote } from "./runModel";
import { useSideSlot } from "./sessionContext";
import type { Line } from "./types";
import styles from "./Session.module.css";

const NARROW_TASKS = 6;

function StateWordV3({ word, className = "" }: { word: Word; className?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)} ${className}`.trim()} title={word.detail}>
      {word.word}
    </span>
  );
}

/** Explicit 1-click button view to cancel an active multi-agent team run. */
export function StopRunButtonView({
  active,
  stopping,
  compact = false,
  error,
  onStop,
}: {
  active: boolean;
  stopping: boolean;
  compact?: boolean;
  error?: string;
  onStop: () => void;
}) {
  if (!active) return null;
  return (
    <button
      type="button"
      className={compact ? "ghost small danger" : "v3-btn danger"}
      disabled={stopping}
      onClick={onStop}
      title={error ?? "立即终止整个多智能体团队任务（不只是打断当前回复）"}
    >
      {stopping ? "正在终止…" : "终止团队任务"}
    </button>
  );
}

function Progress({
  run,
  word,
  lines,
  picker,
  stop,
  cancelError,
  narrow,
}: {
  run: Run;
  word: Word;
  lines: Line[];
  picker?: ReactNode;
  stop?: ReactNode;
  cancelError?: string;
  narrow: boolean;
}) {
  const done = lines.filter((l) => l.word.tone === "ok").length;
  const terminal = ["completed", "failed", "cancelled"].includes(run.status);
  const rawNote = terminalRunNote(run);
  const statusNote = rawNote ? firstSentence(rawNote) : undefined;
  return (
    <div className="ca-work-prog">
      <div className="ca-work-prog-top">
        <div className="ca-work-prog-pick">{picker ?? <span className="ca-work-prog-title">这一轮</span>}</div>
        {terminal && <StateWordV3 word={word} />}
        {stop}
      </div>
      {cancelError && (
        <p className="ca-work-foot-err" role="alert" title={cancelError}>
          {cancelError}
        </p>
      )}
      <RailSection
        id="run-progress"
        title="本轮状态"
        aside={lines.length > 0 ? `${done} / ${lines.length}` : word.word}
        defaultOpen
        className={styles.railSubSection}
      >
        {(narrow || statusNote) && (
          <p className="ca-work-now-say" title={statusNote ?? word.detail}>
            {statusNote ? (
              <span className="ca-work-now-text">{statusNote}</span>
            ) : (
              <>
                <StateWordV3 word={word} />{" "}
                <span className="ca-work-now-text">{firstSentence(word.detail)}</span>
              </>
            )}
          </p>
        )}
        {lines.length > 0 && (
          <>
            <div className="ca-work-prog-n" aria-label={`完成 ${done} 个，共 ${lines.length} 个`}>
              {done} / {lines.length} 完成
            </div>
            <div className={`ca-work-ticks ${styles.ticks}`}>
              {lines.map((l) =>
                l.href ? (
                  <a
                    key={l.key}
                    className={`ca-work-tick ${l.word.tone}`}
                    href={l.href}
                    title={`${l.title}：${l.word.word}`}
                    aria-label={`${l.title}，${l.word.word}`}
                  />
                ) : (
                  <span key={l.key} className={`ca-work-tick ${l.word.tone}`} title={`${l.title}：${l.word.word}`} />
                ),
              )}
            </div>
          </>
        )}
      </RailSection>
    </div>
  );
}

function TaskLines({ lines, selected }: { lines: Line[]; selected?: string }) {
  if (!lines.length) return null;
  return (
    <ul className="ca-work-tasks" aria-label="任务">
      {lines.map((l) => {
        const body = (
          <>
            <span className="ca-work-task-n">{l.title}</span>
            {l.who && (
              <span className="ca-work-task-who">
                <Avatar agent={l.who} size={16} />
                <span className="ca-work-task-who-n">{displayName(l.who)}</span>
              </span>
            )}
            <span className={`v3-st ${stClass(l.word.tone)}`}>{l.word.word}</span>
          </>
        );
        return (
          <li key={l.key}>
            {l.href ? (
              <a
                className={`ca-work-task ${selected === l.key ? "on" : ""}`}
                href={l.href}
                title={l.tip}
                aria-current={selected === l.key ? "true" : undefined}
              >
                {body}
              </a>
            ) : (
              <span className="ca-work-task" title={l.tip}>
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
    <div className="v3-ask ca-work-stopped">
      <div className="q">
        <b>Leader 停下了</b>
        <span title={error ?? run.continuation?.next_step ?? undefined}>
          {error ?? "这一轮还没做完，Leader 没有再动"}
        </span>
      </div>
      <button type="button" className="v3-btn primary" disabled={busy} onClick={() => void carryOn()}>
        继续
      </button>
    </div>
  );
}

export function RunNeedsView({
  run,
  asks,
  agents,
  place,
  onContinue,
}: {
  run: Run;
  asks: HumanItem[];
  agents?: Agent[];
  place: "side" | "top";
  onContinue: () => Promise<void>;
}) {
  const { narrow } = useSideSlot();
  const [open, setOpen] = useState(true);
  if ((place === "top") !== narrow) return null;
  const paused = run.status === "paused";
  const allowApply = !["cancelled", "failed"].includes(run.status);
  return (
    <section className={`ca-work-needs ${place}`} aria-label="等你">
      {place === "side" && (
        <button
          type="button"
          className={styles.railSectionToggle}
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open}
        >
          <ChevronRight
            size={13}
            strokeWidth={1.75}
            absoluteStrokeWidth
            aria-hidden="true"
            className={styles.railSectionChev}
          />
          <h3>等你</h3>
        </button>
      )}
      <div className={`ca-work-needs-body ${place === "side" && !open ? styles.needsCollapsed : ""}`.trim()}>
        {paused && (
          <div className="v3-ask">
            <div className="q">
              <b>已暂停</b>
              <span title={run.note ?? undefined}>{firstSentence(run.note ?? "等你决定")}</span>
            </div>
          </div>
        )}
        <LeaderStopped run={run} onContinue={onContinue} />
        {asks.length > 0 && <InlineNeeds items={asks} agents={agents ?? []} />}
        {allowApply && <ApplyButton run={run} />}
      </div>
    </section>
  );
}

/** The round's side: progress, what waits on the person, tasks, settings, changes, and team panel. */
export function RunSideView({
  run,
  tasks,
  agents,
  asks,
  picker,
  selectedTask,
  stopButton,
  cancelError,
  teamPanel,
  onContinue,
  onSavePolicy,
  onOpenChanges,
}: {
  run: Run;
  tasks: Task[];
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  selectedTask?: string;
  stopButton: ReactNode;
  cancelError?: string;
  teamPanel: ReactNode;
  onContinue: () => Promise<void>;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
  onOpenChanges?: () => void;
}) {
  const { narrow } = useSideSlot();
  const [all, setAll] = useState(false);
  const lines = linesOf(run, tasks, agents);
  const word = runWord(run, tasks);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;
  const diffInfo = summarizeRunDiff(run, tasks);
  const showChanges = diffInfo.hasDiff && (diffInfo.changedTaskCount > 0 || run.status === "completed") && Boolean(onOpenChanges);
  const shown = narrow && !all ? lines.slice(0, NARROW_TASKS) : lines;

  return (
    <div className={`ca-work-side ${narrow ? "narrow" : ""}`.trim()}>
      <Progress
        run={run}
        word={word}
        lines={lines}
        picker={picker}
        stop={stopButton}
        cancelError={cancelError}
        narrow={narrow}
      />
      {!narrow && <RunNeedsView run={run} asks={asks} agents={agents} place="side" onContinue={onContinue} />}
      {(lines.length > 0 || narrow) && (
        <RailSection id="run-tasks" title="任务" aside={lines.length > 0 ? `${lines.length} 个` : undefined} defaultOpen>
          {lines.length > 0 ? (
            <>
              <TaskLines lines={shown} selected={selected} />
              {narrow && lines.length > shown.length && (
                <button type="button" className="ca-work-more" onClick={() => setAll(true)}>
                  还有 {lines.length - shown.length} 个任务
                </button>
              )}
            </>
          ) : (
            <p className="ca-work-empty">{run.status === "planning" ? "Leader 在拆计划，任务还没出来" : "这一轮没有任务"}</p>
          )}
        </RailSection>
      )}
      <RoundSettings run={run} onSavePolicy={onSavePolicy} />
      {showChanges && (
        <RailSection
          id="run-changes"
          title="改动与文件"
          aside={diffInfo.changedTaskCount > 0 ? `${diffInfo.changedTaskCount} 个任务` : undefined}
          defaultOpen
        >
          <button type="button" className={styles.runFilesBtn} onClick={onOpenChanges} title="查看这一轮的分支与代码改动">
            <Icon name="diff" size={13} />
            <span>{diffInfo.changedTaskCount > 0 ? `查看改动 (${diffInfo.changedTaskCount})` : "查看改动"}</span>
          </button>
        </RailSection>
      )}
      {teamPanel}
    </div>
  );
}

/** Narrow progress strip under the header that toggles the RunSide drawer. */
export function ProgressStrip({
  run,
  tasks,
  agents,
  inline = false,
  waiting = false,
}: {
  run: Run;
  tasks: Task[];
  agents?: Agent[];
  inline?: boolean;
  waiting?: boolean;
}) {
  const { narrow, open, toggle } = useSideSlot();
  if (!narrow) return null;
  const lines = linesOf(run, tasks, agents);
  const done = lines.filter((l) => l.word.tone === "ok").length;
  const you = waiting || lines.some((l) => l.word.tone === "you");
  const label = `${lines.length > 0 ? `进度 ${done}/${lines.length}` : "进度"}${you ? " · 等你" : ""}`;
  return (
    <button
      type="button"
      className={`ca-work-strip ${inline ? "inline" : ""}`.trim()}
      onClick={toggle}
      aria-expanded={open}
      aria-label={label}
    >
      {lines.length > 0 && (
        <span className="ca-work-mini" aria-hidden="true">
          {lines.map((l) => (
            <i key={l.key} className={l.word.tone} />
          ))}
        </span>
      )}
      <span className="ca-work-strip-x">{lines.length > 0 ? `${done} / ${lines.length}` : "进度"}</span>
      {you && <span className="ca-work-strip-you">等你</span>}
      <Icon name="chevron" size={inline ? 12 : 14} />
    </button>
  );
}
