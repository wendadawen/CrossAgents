// A round's side (docs/design/v4 §2.1): what the person looks at beside the Leader's
// conversation, shared by a work group's page (Work.tsx) and a run's own page (Run.tsx). It
// answers one question — how far has this round got, and is anything waiting on me:
//
//   progress   the round picker, done / total, one tick per task
//   等你       only when something waits on the person
//   tasks      one row per task: its name, who does it, one state word
//
// The only panel left is 设置 (WorkSettingsPanel): 计划 and 合并, each 手动 / 自动. Everything
// else the hub does — continuation, phase models, parallelism, budgets — runs on its defaults
// and is not on the page (docs/design/v4 §1.3).

import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApiError, api, errorText } from "../api";
import { ApplyButton } from "../apply";
import { Avatar, Icon, displayName, firstSentence, isAgent } from "../components";
import { InlineNeeds } from "../inlineask";
import { canReset, failureText, isExhausted, resetBody } from "../lib/continuation";
import { taskState } from "../lib/taskState";
import { useBackHandler } from "../lib/useBackHandler";
import { useSideSlot } from "./Session";
import "../work.css";

/* ---- Words ------------------------------------------------------------------------------- */

/** The look a state word and a tick take: v3's state colours, plus 检查's lighter blue. */
export type Tone = "wait" | "act" | "check" | "back" | "ok" | "you" | "off";

/** A state in one word, its tone, and the longer account for its title. */
export type Word = { word: string; tone: Tone; detail: string };

/** v3's `.v3-st` modifier for a tone (检查 reads like 在做; 排队 and 取消 are plain). */
export const stClass = (tone: Tone) => (tone === "act" || tone === "check" ? "act" : tone === "you" || tone === "ok" || tone === "back" ? tone : "");

/** A task in one word: 排队 / 在做 / 检查 / 退回 / 完成, and 失败 / 取消 / 卡住 when it ended or stopped. */
export function taskWord(task: Task, tasks: Task[]): Word {
  const detail = taskState(task, tasks).word;
  const w = (word: string, tone: Tone): Word => ({ word, tone, detail });
  switch (task.status) {
    case "pending":
      return w("排队", "wait");
    case "running":
    case "retrying":
    case "escalated":
    case "waiting_answer":
      return w("在做", "act");
    case "verifying":
    case "reviewing":
      return w("检查", "check");
    case "passed": {
      const failed = task.report?.interrupted || (task.report?.checks ?? []).some((c) => !c.passed);
      return failed ? w("退回", "back") : w("检查", "check");
    }
    case "stalled":
      return w("卡住", "back");
    case "merged":
      return w("完成", "ok");
    case "failed":
      return w("失败", "back");
    case "cancelled":
      return w("取消", "off");
  }
}

/** Whether a round's result still has to be merged by the person. */
export const awaitsLanding = (run: Run) => run.status === "completed" && !run.landed && !run.in_place;

/**
 * A round in one word, for the round picker: 在做 while the Leader plans, works or wraps up;
 * 等你 while the plan, a pause or the merge waits on the person; 完成, 失败, 取消 once it ended.
 */
export function runWord(run: Run, tasks: Task[] = []): Word {
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  switch (run.status) {
    case "planning":
      return { word: "在做", tone: "act", detail: "Leader 在拆计划" };
    case "awaiting_approval":
      return { word: "等你", tone: "you", detail: "计划等你批准" };
    case "running":
      return allEnded ? { word: "在做", tone: "act", detail: "任务都结束了，Leader 在收尾" } : { word: "在做", tone: "act", detail: "任务在做" };
    case "paused":
      return { word: "等你", tone: "you", detail: run.note ?? "已暂停，等你决定" };
    case "completed":
      if (awaitsLanding(run)) return { word: "等你", tone: "you", detail: `做完了，等你合并到 ${run.base_branch}` };
      return { word: "完成", tone: "ok", detail: run.landed ? `已经在 ${run.base_branch} 上` : run.in_place ? "改动已直接写在文件夹里" : "完成" };
    case "failed":
      return { word: "失败", tone: "back", detail: run.note ?? "失败" };
    case "cancelled":
      return { word: "取消", tone: "off", detail: "已取消" };
  }
}

/**
 * The round's word for the header (docs/design/v4 第 3 点): only 在做, 等你 and 失败. A round
 * that ended well, or was cancelled, says nothing there: it is not a state anyone acts on.
 */
export function headWord(run: Run, tasks: Task[] = []): Word | undefined {
  const word = runWord(run, tasks);
  return word.tone === "act" || word.tone === "you" || word.word === "失败" ? word : undefined;
}

/** A state word as v3 draws it. */
export function StateWordV3({ word, className = "" }: { word: Word; className?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)} ${className}`.trim()} title={word.detail}>
      {word.word}
    </span>
  );
}

/* ---- The panel that slides in from the right ---------------------------------------------- */

/**
 * A drawer over the page's right edge (v3-d-work-set.png): a title, a close button, a body
 * that scrolls, and an optional footer for 取消 / 保存. Esc, the back gesture and a click on
 * the scrim close it; it takes focus when it opens and gives it back when it closes.
 */
export function SidePanel({ title, onClose, footer, children }: { title: string; onClose: () => void; footer?: ReactNode; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useBackHandler(true, onClose);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    ref.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      before?.focus?.();
    };
  }, [onClose]);
  return createPortal(
    <div className="ca-work-panel-layer">
      <div className="ca-work-panel-scrim" onClick={onClose} />
      <div className="ca-work-panel" role="dialog" aria-label={title} tabIndex={-1} ref={ref}>
        <div className="ca-work-panel-head">
          <h2>{title}</h2>
          <button type="button" className="v3-ib sm" onClick={onClose} aria-label="关闭" title="关闭">
            <Icon name="close" size={15} />
          </button>
        </div>
        <div className="ca-work-panel-body">{children}</div>
        {footer && <div className="ca-work-panel-foot">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}

/** 手动 / 自动, the v3 segmented choice. */
export function Seg<T extends string>({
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

/* ---- The side itself ----------------------------------------------------------------------- */

/** The rows the side lists: the tasks once there are any, else the plan's tasks waiting to start. */
type Line = { key: string; title: string; word: Word; who?: Agent; href?: string; tip: string };

/** Who does a task, as the person knows them: the teammate an execution session was started from. */
function doerOf(task: Task, agents?: Agent[]): Agent | undefined {
  const find = (id: string | null) => (id ? agents?.find((a) => a.id === id) : undefined);
  return find(task.worker_template) ?? find(task.assignee);
}

function linesOf(run: Run, tasks: Task[], agents?: Agent[]): Line[] {
  if (tasks.length) {
    return tasks.map((task) => {
      const word = taskWord(task, tasks);
      const going = !["merged", "failed", "cancelled"].includes(task.status);
      const tip = [task.title, going && task.progress ? task.progress : word.detail].filter(Boolean).join("\n");
      return { key: task.id, title: task.title, word, who: doerOf(task, agents), href: `#/runs/${run.id}/tasks/${task.id}`, tip };
    });
  }
  const waiting = run.status === "awaiting_approval";
  const fallback = agents?.find((a) => a.id === run.config.worker);
  return run.plan.map((p): Line => ({
    key: p.key,
    title: p.title,
    word: waiting ? { word: "等你", tone: "you", detail: "计划等你批准" } : { word: "排队", tone: "wait", detail: "还没开始" },
    who: (p.assignee ? agents?.find((a) => isAgent(a, p.assignee)) : undefined) ?? fallback,
    tip: [p.title, p.spec.goal].filter(Boolean).join("\n"),
  }));
}

/** How many are done out of how many, and one tick per row in its state's colour. */
function Progress({ lines, picker }: { lines: Line[]; picker?: ReactNode }) {
  const done = lines.filter((l) => l.word.tone === "ok").length;
  return (
    <div className="ca-work-prog">
      {picker}
      {lines.length > 0 && (
        <>
          <div className="ca-work-big" aria-label={`完成 ${done} 个，共 ${lines.length} 个`}>
            {done}
            <small> / {lines.length}</small>
          </div>
          <div className="ca-work-ticks" style={{ gridTemplateColumns: `repeat(${Math.min(lines.length, 12)}, minmax(0, 1fr))` }}>
            {lines.map((l) =>
              l.href ? (
                <a key={l.key} className={`ca-work-tick ${l.word.tone}`} href={l.href} title={`${l.title}：${l.word.word}`} aria-label={`${l.title}，${l.word.word}`} />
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

/** The tasks, one line each: the name, who does it (face and name), one state word. */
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
              <a className={`ca-work-task ${selected === l.key ? "on" : ""}`} href={l.href} title={l.tip} aria-current={selected === l.key ? "true" : undefined}>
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

/**
 * 「Leader 停下了」: the hub woke the Leader as often as it may and the round still stands
 * (docs/design/v4 第 8 点). 继续 hands the allowance out again; nothing else about the
 * wakeups is on the page.
 */
function LeaderStopped({ run }: { run: Run }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  if (!isExhausted(run) || !canReset(run)) return null;
  async function carryOn() {
    setBusy(true);
    setError(undefined);
    try {
      await api.updateRunPolicy(run.id, resetBody());
    } catch (err) {
      setError(failureText(err instanceof ApiError ? err.status : 0, errorText(err)));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="v3-ask ca-work-stopped">
      <div className="q">
        <b>Leader 停下了</b>
        <span title={error ?? run.continuation?.next_step ?? undefined}>{error ?? "这一轮还没做完，Leader 没有再动"}</span>
      </div>
      <button type="button" className="v3-btn primary" disabled={busy} onClick={() => void carryOn()}>
        继续
      </button>
    </div>
  );
}

/**
 * What waits on the person in this round: its open questions, a pause, the Leader stopped, a
 * result to apply to the folder, a failure's note. Shown in the side while there is one; with
 * no side beside the conversation (narrow), the same block goes above the conversation instead
 * (`place="top"`).
 */
export function RunNeeds({ run, asks, agents, place }: { run: Run; asks: HumanItem[]; agents?: Agent[]; place: "side" | "top" }) {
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
        <LeaderStopped run={run} />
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

/** How many task rows the phone's sheet shows before 「还有 N 个」. */
const NARROW_TASKS = 6;

/**
 * The same side where it opens over the conversation (a phone, a narrow window): the count done
 * as the one big number, one line that says where the round stands, the ticks, then the first tasks, each opening its task. The round
 * picker is a small control beside the state; what waits on the person stands above the
 * conversation already (RunNeeds place="top").
 */
function NarrowSide({ run, tasks, lines, picker, selected }: { run: Run; tasks: Task[]; lines: Line[]; picker?: ReactNode; selected?: string }) {
  const [all, setAll] = useState(false);
  const word = runWord(run, tasks);
  const done = lines.filter((l) => l.word.tone === "ok").length;
  const shown = all ? lines : lines.slice(0, NARROW_TASKS);
  return (
    <div className="ca-work-side narrow">
      <div className="ca-work-now">
        <div className="ca-work-now-top">
          {lines.length > 0 && (
            <span className="ca-work-now-n" aria-label={`完成 ${done} 个，共 ${lines.length} 个`}>
              <b>{done}</b>
              <span>/ {lines.length}</span>
            </span>
          )}
          <span className="ca-work-now-pick">{picker}</span>
        </div>
        <p className="ca-work-now-say" title={word.detail}>
          <StateWordV3 word={word} />
          <span className="ca-work-now-text">{firstSentence(word.detail)}</span>
        </p>
        {lines.length > 0 && (
          <div className="ca-work-mini wide" aria-hidden="true">
            {lines.map((l) => (
              <i key={l.key} className={l.word.tone} />
            ))}
          </div>
        )}
      </div>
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
    </div>
  );
}

/**
 * The round's side: progress, what waits on the person, the tasks. `picker` is the work
 * group's round picker (第 N 轮 ⌄); a run's own page has none.
 */
export function RunSide({
  run,
  tasks,
  agents,
  asks,
  picker,
  selectedTask,
}: {
  run: Run;
  tasks: Task[];
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  selectedTask?: string;
}) {
  const { narrow } = useSideSlot();
  const lines = linesOf(run, tasks, agents);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;
  if (narrow) return <NarrowSide run={run} tasks={tasks} lines={lines} picker={picker} selected={selected} />;
  return (
    <div className="ca-work-side">
      <Progress lines={lines} picker={picker} />
      <RunNeeds run={run} asks={asks} agents={agents} place="side" />
      <TaskLines lines={lines} selected={selected} />
    </div>
  );
}

/**
 * The same progress where the side does not fit (a phone, a narrow window): a strip under the
 * header, small ticks and 7 / 12, that opens the side as a sheet.
 */
export function ProgressStrip({ run, tasks, agents, inline = false, waiting = false }: { run: Run; tasks: Task[]; agents?: Agent[]; inline?: boolean; waiting?: boolean }) {
  const { narrow, open, toggle } = useSideSlot();
  if (!narrow) return null;
  const lines = linesOf(run, tasks, agents);
  const done = lines.filter((l) => l.word.tone === "ok").length;
  const you = waiting || lines.some((l) => l.word.tone === "you");
  const label = `${lines.length > 0 ? `完成 ${done} 个，共 ${lines.length} 个` : "进度"}${you ? "，有事等你" : ""}，${open ? "收起" : "打开"}这一轮`;
  return (
    // `inline`: in the header, under the title, in place of the Leader's name (docs/design/v4
    // §6.4): the progress costs no row of its own on a phone.
    <button type="button" className={`ca-work-strip ${inline ? "inline" : ""}`.trim()} onClick={toggle} aria-expanded={open} aria-label={label}>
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

/* ---- 设置 ---------------------------------------------------------------------------------- */

const MANUAL_AUTO = [
  { key: "manual", label: "手动" },
  { key: "auto", label: "自动" },
] as const;

/**
 * 设置 (docs/design/v4 第 9 点): the only two things a work group asks the person — whether a
 * plan waits for their approval, and whether a finished round waits for them to merge it.
 * Saved on this round; the rounds after it start from it (orchestrator work.rs).
 */
export function WorkSettingsPanel({ run, onClose, onDone }: { run: Run; onClose: () => void; onDone: () => void }) {
  const policy = run.config.policy;
  const [plan, setPlan] = useState<"manual" | "auto">(policy.plan_approval === "auto" ? "auto" : "manual");
  // A run set to open a pull request keeps that until the person picks one of the two.
  const [land, setLand] = useState<LandPolicy>(policy.land);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const planValue: PlanApproval = plan === "auto" ? "auto" : "required";
  const changed = planValue !== policy.plan_approval || land !== policy.land;

  async function save() {
    setBusy(true);
    setError(undefined);
    try {
      await api.updateRunPolicy(run.id, {
        reset_attempts: false,
        ...(planValue !== policy.plan_approval ? { plan_approval: planValue } : {}),
        ...(land !== policy.land ? { land } : {}),
      });
      onDone();
      onClose();
    } catch (err) {
      setError(failureText(err instanceof ApiError ? err.status : 0, errorText(err)));
    } finally {
      setBusy(false);
    }
  }

  const footer = (
    <>
      {error && (
        <span className="ca-work-foot-err" role="alert" title={error}>
          {error}
        </span>
      )}
      <button type="button" className="v3-btn" onClick={onClose}>
        取消
      </button>
      <button type="button" className="v3-btn primary" disabled={busy || !changed} onClick={() => void save()}>
        保存
      </button>
    </>
  );

  return (
    <SidePanel title="设置" onClose={onClose} footer={footer}>
      <div className="ca-work-row">
        <span className="ca-work-row-l">
          计划
          <small className="ca-work-row-sub">{plan === "auto" ? "Leader 拆好就开始" : "等你批准再开始"}</small>
        </span>
        <Seg label="计划" value={plan} options={[...MANUAL_AUTO]} disabled={busy} onChange={setPlan} />
      </div>
      <div className="ca-work-row">
        <span className="ca-work-row-l">
          合并
          <small className="ca-work-row-sub">{land === "auto" ? `做完 Leader 自己合并到 ${run.base_branch}` : land === "pr" ? "做完 Leader 开一个 PR" : `做完等你合并到 ${run.base_branch}`}</small>
        </span>
        <Seg<string>
          label="合并"
          value={land}
          options={land === "pr" ? [...MANUAL_AUTO, { key: "pr", label: "PR" }] : [...MANUAL_AUTO]}
          disabled={busy}
          onChange={(v) => setLand(v as LandPolicy)}
        />
      </div>
    </SidePanel>
  );
}
