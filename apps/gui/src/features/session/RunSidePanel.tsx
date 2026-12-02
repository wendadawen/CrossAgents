import { useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApplyButton } from "../../views/widgets/apply";
import { Avatar } from "../../ui/Avatar";
import "../../views/Rail.module.css";
import { Icon } from "../../ui";
import { displayName, firstSentence } from "../../lib/text";
import { InlineNeeds } from "../../views/widgets/inlineask";
import { canReset, isExhausted } from "../../lib/continuation";
import { stClass, type Word } from "../../lib/taskWord";
import { RailSection } from "./RailSection";
import { RoundSettings } from "./RoundSettings";
import { linesOf, runWord, terminalRunNote } from "./runModel";
import { useSideSlot } from "./sessionContext";
import type { Line } from "./types";
import styles from "./Session.module.css";

function StateWordV3({ word, className = "" }: { word: Word; className?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)} ${className}`.trim()} title={word.detail}>
      {word.word}
    </span>
  );
}

function Progress({
  run,
  word,
  lines,
  picker,
  narrow,
}: {
  run: Run;
  word: Word;
  lines: Line[];
  picker?: ReactNode;
  narrow: boolean;
}) {
  const done = lines.filter((l) => l.word.tone === "ok").length;
  const terminal = ["completed", "failed", "cancelled"].includes(run.status);
  const rawNote = terminalRunNote(run);
  const statusNote = rawNote ? firstSentence(rawNote) : undefined;
  return (
    <div className="ca-work-prog">
      <div className="ca-work-prog-top">
        <div className="ca-work-prog-pick">{picker ?? <span className="ca-work-prog-title">当前任务</span>}</div>
        {terminal && <StateWordV3 word={word} />}
      </div>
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
          {error ?? "当前执行尚未完成，Leader 已暂停推进"}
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

/** The round's side: progress, what waits on the person, tasks, settings, and team panel. */
export function RunSideView({
  run,
  tasks,
  agents,
  asks,
  picker,
  selectedTask,
  teamPanel,
  onContinue,
  onSavePolicy,
}: {
  run: Run;
  tasks: Task[];
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  selectedTask?: string;
  teamPanel: ReactNode;
  onContinue: () => Promise<void>;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
}) {
  const { narrow } = useSideSlot();
  const lines = linesOf(run, tasks, agents);
  const word = runWord(run, tasks);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;

  return (
    <div className={`ca-work-side ${narrow ? "narrow" : ""}`.trim()}>
      <Progress
        run={run}
        word={word}
        lines={lines}
        picker={picker}
        narrow={narrow}
      />
      {!narrow && <RunNeedsView run={run} asks={asks} agents={agents} place="side" onContinue={onContinue} />}
      {(lines.length > 0 || narrow) && (
        <RailSection id="run-tasks" title="任务" aside={lines.length > 0 ? `${lines.length} 个` : undefined} defaultOpen>
          {lines.length > 0 ? (
            <TaskLines lines={lines} selected={selected} />
          ) : (
            <p className="ca-work-empty">{run.status === "planning" ? "Leader 正在拆解计划，暂未生成任务" : "暂无任务"}</p>
          )}
        </RailSection>
      )}
      <RoundSettings run={run} onSavePolicy={onSavePolicy} />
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
