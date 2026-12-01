import { useEffect, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApplyButton } from "../../apply";
import { Avatar, Icon, displayName, firstSentence } from "../../components";
import { InlineNeeds } from "../../inlineask";
import { canReset, isExhausted } from "../../lib/continuation";
import { stClass, type Word } from "../../lib/taskWord";
import { linesOf, runWord, summarizeRunDiff } from "./runModel";
import { useSideSlot } from "./sessionContext";
import type { Line } from "./types";
import styles from "./Session.module.css";

const NARROW_TASKS = 6;

const MANUAL_AUTO = [
  { key: "manual", label: "手动" },
  { key: "auto", label: "自动" },
] as const;

function StateWordV3({ word, className = "" }: { word: Word; className?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)} ${className}`.trim()} title={word.detail}>
      {word.word}
    </span>
  );
}

function Seg<T extends string>({
  value,
  options,
  onChange,
  disabled,
  label,
}: {
  value: T;
  options: { key: T; label: string; title?: string }[];
  onChange: (v: T) => void;
  disabled?: boolean;
  label: string;
}) {
  return (
    <div className="v3-seg" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.key}
          type="button"
          role="radio"
          aria-checked={value === o.key}
          className={value === o.key ? "on" : ""}
          title={o.title}
          disabled={disabled}
          onClick={() => onChange(o.key)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Explicit 1-click button view to cancel an active project run. */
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
      title={error ?? "立即停止这一轮项目及所有队员任务"}
    >
      {stopping ? "正在停止…" : "停止项目"}
    </button>
  );
}

function Progress({ lines, picker, stop }: { lines: Line[]; picker?: ReactNode; stop?: ReactNode }) {
  const done = lines.filter((l) => l.word.tone === "ok").length;
  return (
    <div className="ca-work-prog">
      <div className="ca-work-prog-top">
        <div className="ca-work-prog-pick">{picker ?? <span className="ca-work-prog-title">这一轮</span>}</div>
        {stop}
      </div>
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
  if ((place === "top") !== narrow) return null;
  const paused = run.status === "paused";
  const failedNote = run.note && ["failed", "cancelled"].includes(run.status) ? run.note : "";
  return (
    <section className={`ca-work-needs ${place}`} aria-label="等你">
      {place === "side" && <h3>等你</h3>}
      <div className="ca-work-needs-body">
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
        <ApplyButton run={run} />
        {failedNote && (
          <p className="ca-work-note" title={failedNote}>
            {firstSentence(failedNote)}
          </p>
        )}
      </div>
    </section>
  );
}

function RoundSettings({
  run,
  onSavePolicy,
}: {
  run: Run;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
}) {
  const [policy, setPolicy] = useState(run.config.policy);
  useEffect(() => setPolicy(run.config.policy), [run.id, run.config.policy]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const plan: "manual" | "auto" = policy.plan_approval === "auto" ? "auto" : "manual";
  const land = policy.land;

  async function save(body: { plan_approval?: PlanApproval; land?: LandPolicy }) {
    setBusy(true);
    setError(undefined);
    try {
      const next = await onSavePolicy(body);
      setPolicy(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="ca-work-set" aria-label="设置">
      <div className="ca-work-set-row">
        <span title={plan === "auto" ? "Leader 拆好就开始" : "等你批准再开始"}>计划</span>
        <Seg
          label="计划"
          value={plan}
          options={[...MANUAL_AUTO]}
          disabled={busy}
          onChange={(v) => v !== plan && void save({ plan_approval: v === "auto" ? "auto" : "required" })}
        />
      </div>
      <div className="ca-work-set-row">
        <span
          title={
            land === "auto"
              ? `做完 Leader 自己合并到 ${run.base_branch}`
              : land === "pr"
                ? "做完 Leader 开一个 PR"
                : `做完等你合并到 ${run.base_branch}`
          }
        >
          合并
        </span>
        <Seg<string>
          label="合并"
          value={land}
          options={land === "pr" ? [...MANUAL_AUTO, { key: "pr", label: "PR" }] : [...MANUAL_AUTO]}
          disabled={busy}
          onChange={(v) => v !== land && void save({ land: v as LandPolicy })}
        />
      </div>
      {error && (
        <p className="ca-work-foot-err" role="alert" title={error}>
          {error}
        </p>
      )}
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
  stopButton,
  cancelError,
  teamPanel,
  onContinue,
  onSavePolicy,
  onOpenChanges,
  onOpenFiles,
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
  onOpenFiles?: () => void;
}) {
  const { narrow } = useSideSlot();
  const [all, setAll] = useState(false);
  const lines = linesOf(run, tasks, agents);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;
  const diffInfo = summarizeRunDiff(run, tasks);
  const filesRow =
    (diffInfo.hasDiff && onOpenChanges) || (diffInfo.hasRepo && onOpenFiles) ? (
      <div className={styles.runFilesRow}>
        {diffInfo.hasDiff && onOpenChanges && (
          <button type="button" className={styles.runFilesBtn} onClick={onOpenChanges} title="查看这一轮的分支与代码改动">
            <Icon name="diff" size={13} />
            <span>{diffInfo.changedTaskCount > 0 ? `改动 (${diffInfo.changedTaskCount})` : "查看改动"}</span>
          </button>
        )}
        {diffInfo.hasRepo && onOpenFiles && (
          <button type="button" className={styles.runFilesBtn} onClick={onOpenFiles} title="浏览工作区文件">
            <Icon name="folder" size={13} />
            <span>浏览文件</span>
          </button>
        )}
      </div>
    ) : null;

  if (narrow) {
    const word = runWord(run, tasks);
    const shown = all ? lines : lines.slice(0, NARROW_TASKS);
    return (
      <div className="ca-work-side narrow">
        <Progress lines={lines} picker={picker} stop={stopButton} />
        {cancelError && (
          <p className="ca-work-foot-err" role="alert" title={cancelError}>
            {cancelError}
          </p>
        )}
        <p className="ca-work-now-say" title={word.detail}>
          <StateWordV3 word={word} />
          <span className="ca-work-now-text">{firstSentence(word.detail)}</span>
        </p>
        {lines.length > 0 ? (
          <>
            <TaskLines lines={shown} selected={selected} />
            {lines.length > shown.length && (
              <button type="button" className="ca-work-more" onClick={() => setAll(true)}>
                还有 {lines.length - shown.length} 个任务
              </button>
            )}
          </>
        ) : (
          <p className="ca-work-empty">{run.status === "planning" ? "Leader 在拆计划，任务还没出来" : "这一轮没有任务"}</p>
        )}
        <RoundSettings run={run} onSavePolicy={onSavePolicy} />
        {filesRow}
        {teamPanel}
      </div>
    );
  }

  return (
    <div className="ca-work-side">
      <Progress lines={lines} picker={picker} stop={stopButton} />
      {cancelError && (
        <p className="ca-work-foot-err" role="alert" title={cancelError}>
          {cancelError}
        </p>
      )}
      <RunNeedsView run={run} asks={asks} agents={agents} place="side" onContinue={onContinue} />
      <TaskLines lines={lines} selected={selected} />
      <RoundSettings run={run} onSavePolicy={onSavePolicy} />
      {filesRow}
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
