// A round's side (docs/design/v3, v3-d-work*.png): what the person looks at beside the lead's
// conversation, shared by a work group's page (Work.tsx) and a run's own page (Run.tsx).
//
//   progress   the round picker, one big number, one tick per task
//   needs you  only when something waits on the person
//   tasks      one row per task, one state word each
//   facts      主导 / 成员 / 并发 / 花费, the doors to 成员 and 花费明细
//
// Everything else a round has — its branch and folder, notes, issues, the trace, the policy — sits
// in panels that slide in from the right (SidePanel), opened from the facts, the header's 设置 or
// its ⋯ menu. Explanations live in titles, never on the page.

import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Ellipsis } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { LeadPhaseModels } from "@bindings/LeadPhaseModels";
import { ApiError, api, errorText } from "../api";
import { ApplyButton } from "../apply";
import { Avatar, ErrorBox, Icon, Prose, agentLine, agentName, ago, displayName, firstSentence, sessionHref, time } from "../components";
import { OutcomeChip, freshLabel } from "../handoff";
import { useHubData, usePlugins } from "../hub";
import { InlineNeeds } from "../inlineask";
import { RunIssues } from "../lessons/RunIssues";
import { budgetText } from "../lib/policy";
import {
  MAX_ATTEMPTS_LIMIT,
  MAX_INTERVAL_SECONDS,
  MAX_STUCK_MINUTES,
  canReset,
  draftOf,
  draftProblems,
  failureText,
  isExhausted,
  policyBody,
  resetBody,
  type ContinuationDraft,
  type ContinuationField,
} from "../lib/continuation";
import { t, type Key } from "../lib/i18n";
import { prettyModel } from "../lib/models";
import { relayOf, relayText } from "../lib/relay";
import { taskState } from "../lib/taskState";
import { useBackHandler } from "../lib/useBackHandler";
import { useOperation } from "../lib/features";
import { RunCostBar } from "../costbar";
import { RunSwimlane } from "../swimlane";
import { RunTraceView } from "../trace";
import { modeWords } from "../runmode";
import { useSideSlot } from "./Session";
import "../work.css";

/* ---- Words ------------------------------------------------------------------------------- */

/** The look a state word and a tick take: v3's state colours, plus 检查's lighter blue. */
export type Tone = "wait" | "act" | "check" | "back" | "ok" | "you" | "off";

/** A state in one word, its tone, and the longer account for its title. */
export type Word = { word: string; tone: Tone; detail: string };

/** v3's `.v3-st` modifier for a tone (检查 reads like 在做; 排队 and 取消 are plain). */
export const stClass = (tone: Tone) => (tone === "act" || tone === "check" ? "act" : tone === "you" || tone === "ok" || tone === "back" ? tone : "");

/** A task in one word: 排队 / 在做 / 检查 / 退回 / 完成, and 失败 / 取消 / 停滞 when it ended or stopped. */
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
      return w("停滞", "back");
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

/** A round in one word, for the header and the round picker. */
export function runWord(run: Run, tasks: Task[] = []): Word {
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  switch (run.status) {
    case "planning":
      return { word: "规划", tone: "act", detail: "主导正在把需求拆成计划" };
    case "awaiting_approval":
      return { word: "待批准", tone: "you", detail: "计划等你批准" };
    case "running":
      return allEnded
        ? { word: "收尾", tone: "act", detail: "任务都结束了，主导在收尾" }
        : { word: "进行中", tone: "act", detail: "成员在做任务" };
    case "paused":
      return { word: "暂停", tone: "you", detail: run.note ?? "等你决定" };
    case "completed":
      if (run.landed) return { word: "已合并", tone: "ok", detail: `已合并到 ${run.base_branch}` };
      if (awaitsLanding(run)) return { word: "待合并", tone: "you", detail: `结果在 ${run.branch}，还没进 ${run.base_branch}` };
      return { word: "完成", tone: "ok", detail: run.in_place ? "改动已直接写在文件夹里" : "完成" };
    case "failed":
      return { word: "失败", tone: "back", detail: run.note ?? "失败" };
    case "cancelled":
      return { word: "取消", tone: "off", detail: "已取消" };
  }
}

/** A state word as v3 draws it. */
export function StateWordV3({ word, className = "" }: { word: Word; className?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)} ${className}`.trim()} title={word.detail}>
      {word.word}
    </span>
  );
}

/** Dollars as the facts show them: cents, or a tenth of a cent under ten cents. */
export const usd = (n: number) => `$${n.toFixed(n >= 0.1 || n === 0 ? 2 : 3)}`;

/** What the round spent so far, kept fresh as agents report usage; null when the hub cannot say. */
export function useRunCost(runId: string) {
  return useHubData(() => api.runCost(runId).then((c) => c.cost_usd, () => null), [runId], (e) => e.type === "agent.usage");
}

/* ---- The panel that slides in from the right ---------------------------------------------- */

export type PanelKey = "settings" | "members" | "cost" | "details" | "guide";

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

/** A group of rows in a panel, under a small quiet heading. */
function PanelSection({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="ca-work-sec">
      {title && <h3>{title}</h3>}
      {children}
    </section>
  );
}

/** One setting on one line: its name (with its explanation in the title) and its control. */
function Row({ label, tip, htmlFor, children }: { label: string; tip?: string; htmlFor?: string; children: ReactNode }) {
  const name = tip ? (
    <span className="v3-tip" title={tip}>
      {label}
    </span>
  ) : (
    label
  );
  return (
    <div className="ca-work-row">
      {htmlFor ? (
        <label className="ca-work-row-l" htmlFor={htmlFor}>
          {name}
        </label>
      ) : (
        <span className="ca-work-row-l">{name}</span>
      )}
      {children}
    </div>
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

/** An on/off switch, a checkbox underneath. */
function Switch({ id, checked, onChange, disabled }: { id: string; checked: boolean; onChange: (v: boolean) => void; disabled?: boolean }) {
  return (
    <span className="ca-work-sw">
      <input id={id} type="checkbox" role="switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span aria-hidden="true" />
    </span>
  );
}

/* ---- The header's ⋯ ------------------------------------------------------------------------ */

/** A ⋯ item; `phone` ones only show where the header has no room for their own button. */
export type MoreItem = { key: string; label: string; title?: string; danger?: boolean; phone?: boolean; onPick: () => void } | { key: string; sep: true };

/** The header's ⋯: the round's less frequent doors, each a word with its explanation in the title. */
export function MoreMenu({ items, label = "更多" }: { items: MoreItem[]; label?: string }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback((focus = true) => {
    setOpen(false);
    if (focus) button.current?.focus();
  }, []);
  useBackHandler(open, () => close(false));
  useEffect(() => {
    if (!open) return;
    ref.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) close(false);
    };
    window.addEventListener("mousedown", away);
    return () => window.removeEventListener("mousedown", away);
  }, [open, close]);
  const onKey = (e: ReactKeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const list = [...(ref.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
    if (!list.length) return;
    e.preventDefault();
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    list[(at + (e.key === "ArrowDown" ? 1 : -1) + list.length) % list.length].focus();
  };
  const shown = items.filter((item, i) => !("sep" in item) || (i > 0 && i < items.length - 1 && !("sep" in items[i - 1])));
  return (
    <span className="ca-work-more" ref={ref} onKeyDown={open ? onKey : undefined}>
      <button
        ref={button}
        type="button"
        className={`v3-ib ${open ? "on" : ""}`}
        onClick={() => setOpen(!open)}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
      >
        <Ellipsis size={18} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" />
      </button>
      {open && (
        <div className="ca-work-more-menu" role="menu" aria-label={label}>
          {shown.map((item) =>
            "sep" in item ? (
              <div key={item.key} className="ca-work-more-sep" role="separator" />
            ) : (
              <button
                key={item.key}
                type="button"
                role="menuitem"
                className={[item.danger ? "danger" : "", item.phone ? "ca-phone-only" : ""].filter(Boolean).join(" ") || undefined}
                title={item.title}
                onClick={() => {
                  close(false);
                  item.onPick();
                }}
              >
                {item.label}
              </button>
            ),
          )}
        </div>
      )}
    </span>
  );
}

/* ---- The side itself ----------------------------------------------------------------------- */

/** The rows the side lists: the tasks once there are any, else the plan's tasks waiting to start. */
type Line = { key: string; title: string; word: Word; href?: string; tip: string };

function linesOf(run: Run, tasks: Task[], agents?: Agent[]): Line[] {
  if (tasks.length) {
    return tasks.map((task) => {
      const word = taskWord(task, tasks);
      const owner = agentName(agents, task.assignee ?? task.worker_template ?? run.config.worker);
      const tip = [task.title, `${word.detail}，${owner}`, relayText(relayOf(task, run, agents)), task.progress && !["merged", "failed", "cancelled"].includes(task.status) ? task.progress : ""]
        .filter(Boolean)
        .join("\n");
      return { key: task.id, title: task.title, word, href: `#/runs/${run.id}/tasks/${task.id}`, tip };
    });
  }
  const waiting = run.status === "awaiting_approval";
  return run.plan.map((p): Line => ({
    key: p.key,
    title: p.title,
    word: waiting ? { word: "待批准", tone: "you", detail: "计划等你批准" } : { word: "排队", tone: "wait", detail: "还没开始" },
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

/** The tasks, one line each: the name, one state word; the rest of the story is in the title. */
function TaskLines({ lines, selected }: { lines: Line[]; selected?: string }) {
  if (!lines.length) return null;
  return (
    <ul className="ca-work-tasks" aria-label="任务">
      {lines.map((l) => {
        const body = (
          <>
            <span className="ca-work-task-n">{l.title}</span>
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
 * What waits on the person in this round: its open questions, a pause, a result to apply to the
 * folder, a failure's note. Shown in the side while there is one; with no side beside the
 * conversation (narrow), the same block goes above the conversation instead (`place="top"`).
 */
export function RunNeeds({ run, asks, agents, place }: { run: Run; asks: HumanItem[]; agents?: Agent[]; place: "side" | "top" }) {
  const { narrow } = useSideSlot();
  if ((place === "top") !== narrow) return null;
  const paused = run.status === "paused";
  const failedNote = run.note && ["failed", "cancelled"].includes(run.status) ? run.note : "";
  return (
    <section className={`ca-work-needs ${place}`} aria-label="需要你">
      {place === "side" && <h3>需要你</h3>}
      <div className="ca-work-needs-body">
        {paused && (
          <div className="v3-ask">
            <div className="q">
              <b>已暂停</b>
              <span title={run.note ?? undefined}>{firstSentence(run.note ?? "等你决定")}</span>
            </div>
          </div>
        )}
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

/** 主导 / 成员 / 并发 / 花费 at the foot of the side, with the doors to 成员 and 花费明细. */
function Facts({ run, agents, onPanel }: { run: Run; agents?: Agent[]; onPanel: (p: PanelKey) => void }) {
  const cost = useRunCost(run.id);
  const lead = agents?.find((a) => a.id === run.planner);
  const worker = agents?.find((a) => a.id === run.config.worker);
  const modelOf = (a: Agent | undefined, fallback: string) => (a?.model ? prettyModel(a.model) : a ? displayName(a) : fallback);
  return (
    <dl className="ca-work-facts">
      <dt>主导</dt>
      <dd>
        <a href={sessionHref(run.planner)} title={lead ? `${agentLine(lead)}\n打开主导的会话` : "打开主导的会话"}>
          {modelOf(lead, agentName(agents, run.planner))}
        </a>
      </dd>
      <dt>成员</dt>
      <dd>
        <button type="button" className="ca-work-fact-btn" onClick={() => onPanel("members")} title="谁做了哪个任务、交接和时间线">
          {modelOf(worker, agentName(agents, run.config.worker))}
        </button>
      </dd>
      {!run.in_place && (
        <>
          <dt>并发</dt>
          <dd>{run.config.max_parallel}</dd>
        </>
      )}
      <dt>花费</dt>
      <dd>
        <span className="v3-tip" title="按官方价格估算；经第三方中转时以服务商账单为准">
          {cost.data != null ? usd(cost.data) : "—"}
        </span>
      </dd>
      <button type="button" className="v3-link ca-work-facts-link" onClick={() => onPanel("cost")}>
        花费明细
      </button>
    </dl>
  );
}

/**
 * The round's side: progress, what needs the person, the tasks, the facts. `picker` is the
 * work group's round picker (第 N 轮 ⌄); a run's own page has none.
 */
export function RunSide({
  run,
  tasks,
  agents,
  asks,
  picker,
  selectedTask,
  onPanel,
}: {
  run: Run;
  tasks: Task[];
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  selectedTask?: string;
  onPanel: (p: PanelKey) => void;
}) {
  const lines = linesOf(run, tasks, agents);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;
  return (
    <div className="ca-work-side">
      <Progress lines={lines} picker={picker} />
      <RunNeeds run={run} asks={asks} agents={agents} place="side" />
      <TaskLines lines={lines} selected={selected} />
      <Facts run={run} agents={agents} onPanel={onPanel} />
    </div>
  );
}

/**
 * The same progress where the side does not fit (a phone, a narrow window): a strip under the
 * header, small ticks and 7 / 12, that opens the side as a sheet.
 */
export function ProgressStrip({ run, tasks, agents }: { run: Run; tasks: Task[]; agents?: Agent[] }) {
  const { narrow, open, toggle } = useSideSlot();
  if (!narrow) return null;
  const lines = linesOf(run, tasks, agents);
  const done = lines.filter((l) => l.word.tone === "ok").length;
  return (
    <button type="button" className="ca-work-strip" onClick={toggle} aria-expanded={open} aria-label={open ? "收起进度" : "打开进度"}>
      {lines.length > 0 && (
        <span className="ca-work-mini" aria-hidden="true">
          {lines.map((l) => (
            <i key={l.key} className={l.word.tone} />
          ))}
        </span>
      )}
      <span className="ca-work-strip-x">{lines.length > 0 ? `${done} / ${lines.length}` : "进度"}</span>
      <Icon name="chevron" size={14} />
    </button>
  );
}

/* ---- Panels: 成员, 花费明细, 详情 ---------------------------------------------------------- */

/**
 * Who took part (docs/tasks/S1.md §3.5): each task's executions in turn, from its handoff
 * cards — the session (linked; an archived execution session opens too, and can be restored),
 * whether it was started for the task or worked on it itself, and how it went.
 */
function Participants({ tasks, agents }: { tasks: Task[]; agents?: Agent[] }) {
  const [error, setError] = useState<string>();
  const worked = tasks.filter((t) => t.handoffs.length > 0);
  if (!worked.length) return <p className="ca-work-empty">还没有交接</p>;
  async function restore(id: string) {
    setError(undefined);
    try {
      await api.archiveAgent(id, false);
    } catch (err) {
      setError(errorText(err));
    }
  }
  return (
    <div className="ca-work-parts">
      <ErrorBox error={error} />
      {worked.map((task) => (
        <div key={task.id} className="ca-work-part">
          <div className="ca-work-part-head" title={`#${task.key}`}>
            {task.title}
          </div>
          <ul>
            {task.handoffs.map((h, i) => {
              const who = agents?.find((a) => a.id === h.to);
              return (
                <li key={h.id} title={`第 ${i + 1} 次执行，${time(h.at)}`}>
                  <a className="ca-work-part-who" href={sessionHref(h.to)} title="打开这个会话">
                    {who && <Avatar agent={who} size={16} />}
                    {who ? displayName(who) : h.to_name || "?"}
                  </a>
                  <span className="ca-work-part-tag">{freshLabel(h)}</span>
                  <OutcomeChip handoff={h} />
                  {who?.archived_at && (
                    <button type="button" className="v3-link" onClick={() => void restore(h.to)} title="已归档；恢复后可以再被指定用本人">
                      恢复
                    </button>
                  )}
                  {!who && <span className="ca-work-part-tag">已删除</span>}
                  <span className="ca-work-part-at">{ago(h.at)}</span>
                </li>
              );
            })}
          </ul>
        </div>
      ))}
    </div>
  );
}

/** 成员: the team, who did which task (handoffs), and each task's timeline. */
function MembersPanel({ run, tasks, agents }: { run: Run; tasks: Task[]; agents?: Agent[] }) {
  const team = (run.config.team.length ? run.config.team : [run.config.worker]).map((id) => agents?.find((a) => a.id === id)).filter((a): a is Agent => !!a);
  return (
    <>
      <PanelSection title="团队">
        <ul className="ca-work-team">
          <li>
            <a href={sessionHref(run.planner)}>{agentName(agents, run.planner)}</a>
            <span className="ca-work-part-tag">主导</span>
          </li>
          {team.map((a) => (
            <li key={a.id} title={agentLine(a)}>
              <a href={sessionHref(a)}>
                <Avatar agent={a} size={16} />
                {displayName(a)}
              </a>
              {a.id === run.config.worker && (
                <span className="ca-work-part-tag" title="没指定执行人的任务交给它">
                  默认
                </span>
              )}
              {a.id === run.config.escalate && (
                <span className="ca-work-part-tag" title="任务多次失败后升级给它">
                  升级
                </span>
              )}
              {a.id === run.config.reviewer && <span className="ca-work-part-tag">审查</span>}
            </li>
          ))}
        </ul>
      </PanelSection>
      {tasks.length > 0 && (
        <PanelSection title="交接">
          <Participants tasks={tasks} agents={agents} />
        </PanelSection>
      )}
      {tasks.length > 0 && (
        <PanelSection title="泳道">
          <RunSwimlane runId={run.id} />
        </PanelSection>
      )}
    </>
  );
}

/** Notes the run's agents keep for each other (note_write, scope "run"). */
function RunNotes({ runId }: { runId: string }) {
  const notes = useHubData(() => api.notes("run", runId), [runId], (e) => e.type === "note.written");
  const list = notes.data?.notes ?? [];
  if (!list.length) return null;
  return (
    <PanelSection title="笔记">
      {list.map((n) => (
        <div key={n.key} className="ca-work-notecard">
          <code>{n.key}</code>
          <Prose text={n.text} />
        </div>
      ))}
    </PanelSection>
  );
}

/** A run outside git works in the folder itself; git can be set up for the runs after it. */
function InPlaceNote({ run }: { run: Run }) {
  const [state, setState] = useState<"idle" | "busy" | "done">("idle");
  const [error, setError] = useState<string>();
  // `git init` at a caller-supplied path is admin since #retier (access.rs): a write device's
  // 403 greys the button and says which level is missing.
  const init = useOperation("repos.init");
  const denied = init.refused ? `初始化 git 需要「管理」（admin）级别，这个凭据不够。hub 说：${init.reason}` : undefined;
  async function start() {
    setState("busy");
    setError(undefined);
    try {
      await api.initRepo(run.repo);
      setState("done");
    } catch (err) {
      setError(errorText(err));
      setState("idle");
    }
  }
  return (
    <Row label="版本控制" tip="这个文件夹没有 git：任务一次一个、直接改文件，没有分支、对比和合并，改坏了也无法自动撤销。">
      {state === "done" ? (
        <span className="ca-work-row-v">已初始化</span>
      ) : (
        <button type="button" className="v3-btn" disabled={state === "busy" || !!denied} onClick={start} title={denied ?? error ?? `在 ${run.repo} 里 git init，并把现有文件提交为第一个版本`}>
          初始化 git
        </button>
      )}
    </Row>
  );
}

/** 详情: where the round works, the plan (before it is split), notes, issues, and the trace. */
function DetailsPanel({ run, tasks, plan }: { run: Run; tasks: Task[]; plan?: ReactNode }) {
  const mode = modeWords(run);
  return (
    <>
      <PanelSection title="位置">
        <Row label="方式" tip={mode.title}>
          <span className="ca-work-row-v">{mode.label}</span>
        </Row>
        {run.in_place ? (
          <InPlaceNote run={run} />
        ) : (
          <Row label="分支">
            <code className="ca-work-row-v" title={`${run.base_branch} → ${run.branch}`}>
              {run.branch}
            </code>
          </Row>
        )}
        {!run.in_place && (
          <Row label="基线">
            <code className="ca-work-row-v">{run.base_branch}</code>
          </Row>
        )}
        <Row label="目录">
          <span className="ca-work-row-v" title={run.repo}>
            {run.repo}
          </span>
        </Row>
        <Row label="开始">
          <span className="ca-work-row-v" title={time(run.created_at)}>
            {ago(run.created_at)}
          </span>
        </Row>
      </PanelSection>
      {plan && !tasks.length && run.plan.length > 0 && <PanelSection title="计划">{plan}</PanelSection>}
      <RunNotes runId={run.id} />
      <div className="ca-work-issues">
        <RunIssues runId={run.id} lead={run.planner} />
      </div>
      {tasks.length > 0 && (
        <PanelSection title="追溯">
          <RunTraceView runId={run.id} />
        </PanelSection>
      )}
    </>
  );
}

/** What to say about a limit the person has to fix before the policy can be saved. */
const INVALID_FIELD: Record<ContinuationField, Key> = {
  maxAttempts: "continuation.invalidMax",
  intervalSeconds: "continuation.invalidInterval",
  stuckMinutes: "continuation.invalidStuck",
};

const CONTINUATION_LABELS: Record<string, Key> = {
  ended: "continuation.phase.ended", paused: "continuation.phase.paused", waiting_approval: "continuation.phase.waiting_approval",
  unavailable: "continuation.phase.unavailable", waiting_human: "continuation.phase.waiting_human", working: "continuation.phase.working",
  waiting_tasks: "continuation.phase.waiting_tasks", waiting_checks: "continuation.phase.waiting_checks", finalize: "continuation.phase.finalize",
  continue: "continuation.phase.continue", recover: "continuation.phase.recover", exhausted: "continuation.phase.exhausted",
};
const continuationLabel = (phase: string) => (CONTINUATION_LABELS[phase] ? t(CONTINUATION_LABELS[phase]) : phase);

/**
 * 停滞提醒 in 本轮设置: automatic continuation on or off, its limits while on, and how many
 * wakeups it has used, with the button that hands the allowance out again. Words from the
 * dictionary (lib/i18n.test.ts checks this part says none itself).
 */
function StallRows({
  run,
  agents,
  draft,
  setDraft,
  busy,
  onReset,
}: {
  run: Run;
  agents?: Agent[];
  draft: ContinuationDraft;
  setDraft: (d: ContinuationDraft) => void;
  busy: boolean;
  onReset: () => void;
}) {
  const policy = run.config.policy;
  const state = run.continuation;
  const exhausted = isExhausted(run);
  const problems = draftProblems(draft);
  const tip = [
    t("continuation.hint"),
    state ? t("continuation.summary", { phase: continuationLabel(state.phase), attempts: state.attempts, max: policy.continuation?.max_attempts ?? 0 }) : "",
    state?.next_step ?? "",
    state ? t("continuation.owner", { name: agentName(agents, state.owner) }) : "",
    state?.next_at ? t("continuation.nextCheck", { time: time(state.next_at) }) : "",
    state?.delivery_error ? t("continuation.deliveryError", { error: state.delivery_error }) : "",
  ]
    .filter(Boolean)
    .join("\n");
  return (
    <>
      <Row label={t("continuation.row.stall")} tip={tip} htmlFor="ca-set-stall">
        <Switch id="ca-set-stall" checked={draft.enabled} disabled={busy} onChange={(enabled) => setDraft({ ...draft, enabled })} />
      </Row>
      {draft.enabled && (
        <>
          <Row label={t("continuation.row.times")} tip={t("continuation.maxAttempts")} htmlFor="ca-set-max">
            <input id="ca-set-max" type="number" min={1} max={MAX_ATTEMPTS_LIMIT} value={draft.maxAttempts} disabled={busy} onChange={(e) => setDraft({ ...draft, maxAttempts: e.target.value })} />
          </Row>
          <Row label={t("continuation.row.interval")} tip={t("continuation.interval")} htmlFor="ca-set-interval">
            <input id="ca-set-interval" type="number" min={1} max={MAX_INTERVAL_SECONDS} value={draft.intervalSeconds} disabled={busy} onChange={(e) => setDraft({ ...draft, intervalSeconds: e.target.value })} />
          </Row>
          <Row label={t("continuation.row.report")} tip={[t("continuation.stuck"), t("continuation.stuckHint")].join("\n")} htmlFor="ca-set-stuck">
            <input id="ca-set-stuck" type="number" min={1} max={MAX_STUCK_MINUTES} placeholder={t("continuation.stuckOff")} value={draft.stuckMinutes} disabled={busy} onChange={(e) => setDraft({ ...draft, stuckMinutes: e.target.value })} />
          </Row>
          {problems.length > 0 && <p className="ca-work-warn">{problems.map((field) => t(INVALID_FIELD[field])).join(" ")}</p>}
        </>
      )}
      {state && (
        <Row label={t("continuation.row.woken")} tip={canReset(run) ? t("continuation.resetHint") : t("continuation.resetDisabled")}>
          <span className={`ca-work-row-v ${exhausted ? "back" : ""}`}>
            {state.attempts} / {policy.continuation?.max_attempts ?? 0}
          </span>
          <button type="button" className={`v3-btn ${exhausted ? "primary" : ""}`} disabled={busy || !canReset(run)} onClick={onReset}>
            {t("continuation.row.clear")}
          </button>
        </Row>
      )}
    </>
  );
}

/**
 * 本轮设置 (v3-d-work-set.png): one line per setting. What the hub fixes when the plan is
 * approved — 计划, 合并, the members' model, 并发, 预算 — is shown as it is (before approval it is
 * chosen on the plan card); what an already started round can still change — the lead's phase
 * models and 停滞提醒 (automatic continuation) — is edited here and saved together.
 */
function SettingsPanel({ run, agents, onClose, onDone }: { run: Run; agents?: Agent[]; onClose: () => void; onDone: () => void }) {
  const plugins = usePlugins();
  const policy = run.config.policy;
  const lead = agents?.find((a) => a.id === run.planner);
  const worker = agents?.find((a) => a.id === run.config.worker);
  const fixed = run.status === "awaiting_approval" ? "在计划卡片里选，批准时生效" : "本轮开始后不能改";
  const current = policy.lead_models;
  const [phased, setPhased] = useState(Boolean(current?.plan || current?.coordinate || current?.verify));
  const [models, setModels] = useState<{ plan: string; coordinate: string; verify: string }>({
    plan: current?.plan ?? "",
    coordinate: current?.coordinate ?? "",
    verify: current?.verify ?? "",
  });
  const [draft, setDraft] = useState(() => draftOf(run));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const problems = draftProblems(draft);

  const offered = plugins.data?.find((p) => p.name === lead?.plugin)?.models ?? [];
  const optionsFor = (val: string) => (val && !offered.includes(val) ? [val, ...offered] : offered);

  const leadModels = (): LeadPhaseModels | null => {
    if (!phased) return null;
    const p = models.plan.trim() || null;
    const c = models.coordinate.trim() || null;
    const v = models.verify.trim() || null;
    return !p && !c && !v ? null : { plan: p, coordinate: c, verify: v };
  };

  async function save() {
    const body = policyBody(draft);
    if (!body) return;
    setBusy(true);
    setError(undefined);
    try {
      await api.updateRunPolicy(run.id, { ...body, lead_models: leadModels() });
      onDone();
      onClose();
    } catch (err) {
      setError(t("continuation.saveFailed", { error: failureText(err instanceof ApiError ? err.status : 0, errorText(err)) }));
    } finally {
      setBusy(false);
    }
  }

  async function reset() {
    setBusy(true);
    setError(undefined);
    try {
      await api.updateRunPolicy(run.id, resetBody());
      onDone();
    } catch (err) {
      setError(t("continuation.resetFailed", { error: failureText(err instanceof ApiError ? err.status : 0, errorText(err)) }));
    } finally {
      setBusy(false);
    }
  }

  const manual: { key: string; label: string }[] = [
    { key: "manual", label: "手动" },
    { key: "auto", label: "自动" },
  ];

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
      <button type="button" className="v3-btn primary" disabled={busy || problems.length > 0} title={problems.length ? t("continuation.saveDisabled") : undefined} onClick={() => void save()}>
        保存
      </button>
    </>
  );

  return (
    <SidePanel title="本轮设置" onClose={onClose} footer={footer}>
      <PanelSection title="审批">
        <Row label="计划" tip={`手动：计划等你批准后才开始。自动：直接开工。${fixed}`}>
          <Seg<string> label="计划" value={policy.plan_approval === "auto" ? "auto" : "manual"} options={manual} onChange={() => {}} disabled />
        </Row>
        <Row label="合并" tip={`手动：完成后由你合并到 ${run.base_branch}。自动：主导自己合并。${fixed}`}>
          <Seg<string> label="合并" value={policy.land} options={policy.land === "pr" ? [...manual, { key: "pr", label: "PR" }] : manual} onChange={() => {}} disabled />
        </Row>
      </PanelSection>
      <PanelSection title="成员">
        <Row label="模型" tip={`没指定执行人的任务交给它。${fixed}`}>
          <span className="ca-work-row-v">{worker?.model ? prettyModel(worker.model) : agentName(agents, run.config.worker)}</span>
        </Row>
        {!run.in_place && (
          <Row label="并发" tip={`同时进行的任务数。${fixed}`}>
            <span className="ca-work-row-v">{run.config.max_parallel}</span>
          </Row>
        )}
      </PanelSection>
      <PanelSection title="主导">
        <Row label="模型" tip="在主导的输入框旁切换">
          <span className="ca-work-row-v">{lead?.model ? prettyModel(lead.model) : agentName(agents, run.planner)}</span>
        </Row>
        <Row label="分阶段切换" tip={t("phaseModels.hint", { lead: lead ? `（${lead.name}）` : "" })} htmlFor="ca-set-phased">
          <Switch id="ca-set-phased" checked={phased} disabled={busy} onChange={setPhased} />
        </Row>
        {phased && (
          <>
            {(["plan", "coordinate", "verify"] as const).map((phase) => {
              const label = { plan: "规划", coordinate: "协调", verify: "验收" }[phase];
              const tip = { plan: "规划阶段用的模型", coordinate: "成员干活期间用的模型", verify: "任务都结束后验收和合并用的模型" }[phase];
              const empty = phase === "verify" && models.plan ? t("phaseModels.followPlan", { model: prettyModel(models.plan) }) : t("phaseModels.unchanged");
              return (
                <Row key={phase} label={label} tip={tip} htmlFor={`ca-set-${phase}`}>
                  <select id={`ca-set-${phase}`} value={models[phase]} disabled={busy} onChange={(e) => setModels({ ...models, [phase]: e.target.value })}>
                    <option value="">{empty}</option>
                    {optionsFor(models[phase]).map((m) => (
                      <option key={m} value={m}>
                        {prettyModel(m)}
                      </option>
                    ))}
                  </select>
                </Row>
              );
            })}
          </>
        )}
        <StallRows run={run} agents={agents} draft={draft} setDraft={setDraft} busy={busy} onReset={() => void reset()} />
      </PanelSection>
      <PanelSection title="花费">
        <Row label="预算" tip={fixed}>
          <span className="ca-work-row-v">{budgetText(policy.budget) || "不限"}</span>
        </Row>
      </PanelSection>
    </SidePanel>
  );
}

/** 工作组怎么用, from the ⋯ menu: the flow of a work group, for someone who has not used one. */
const GUIDE_STEPS = [
  "你在对话里提需求，每提一次就是一轮。",
  "主导把需求拆成计划（任务列表）。",
  "你批准计划，并可以为每个任务选执行人。",
  "成员各自在分支里干活，主导验收。",
  "你检查后合并进主分支。下一轮在同一对话里继续提。",
];

/** Whichever panel is open, by key; `plan` is the plan list a run's details show before tasks exist. */
export function RunPanels({
  panel,
  onClose,
  run,
  tasks,
  agents,
  onDone,
  plan,
}: {
  panel: PanelKey | null;
  onClose: () => void;
  run?: Run;
  tasks: Task[];
  agents?: Agent[];
  onDone: () => void;
  plan?: ReactNode;
}) {
  if (!panel) return null;
  if (panel === "guide")
    return (
      <SidePanel title="工作组怎么用" onClose={onClose}>
        <ol className="ca-work-guide">
          {GUIDE_STEPS.map((step) => (
            <li key={step}>{step}</li>
          ))}
        </ol>
      </SidePanel>
    );
  if (!run) return null;
  if (panel === "settings") return <SettingsPanel key={run.id} run={run} agents={agents} onClose={onClose} onDone={onDone} />;
  if (panel === "members")
    return (
      <SidePanel title="成员" onClose={onClose}>
        <MembersPanel run={run} tasks={tasks} agents={agents} />
      </SidePanel>
    );
  if (panel === "cost")
    return (
      <SidePanel title="花费明细" onClose={onClose}>
        <PanelSection>
          <RunCostBar runId={run.id} />
        </PanelSection>
      </SidePanel>
    );
  return (
    <SidePanel title="详情" onClose={onClose}>
      <DetailsPanel run={run} tasks={tasks} plan={plan} />
    </SidePanel>
  );
}

/** The header's 设置 button (v3: an outlined button with the sliders icon). */
export function SettingsButton({ onClick }: { onClick: () => void }) {
  return (
    <button type="button" className="v3-btn ca-work-set-btn" onClick={onClick} title="本轮设置" aria-label="本轮设置">
      <Icon name="sliders" size={14} />
      <span className="ca-work-set-word">设置</span>
    </button>
  );
}
