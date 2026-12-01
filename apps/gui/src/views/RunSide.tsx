// A round's side: what the person looks at beside the Leader's
// conversation, shared by a work group's page (Work.tsx) and a run's own page (Run.tsx). It
// answers one question — how far has this round got, and is anything waiting on me:
//
//   progress   the round picker, done / total, one tick per task
//   等你       only when something waits on the person
//   tasks      one row per task: its name, who does it, one state word
//
// 设置 (计划 and 合并, each 手动 / 自动) sits at the foot of the side as two small segmented
// rows (RoundSettings), saved at once. Everything else the hub does — continuation, phase models, parallelism, budgets — runs on its defaults
// and is not on the page.

import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApiError, api, errorText } from "../api";
import { ApplyButton } from "../apply";
import { Avatar, Icon, displayName, firstSentence, isAgent, sessionHref } from "../components";
import { patchWorkInCache, upsertAgentInCache } from "../hub";
import { isRunActive, stopProjectRun, useStoppingRun } from "../runTree";
import { memberOf, createAgentOn, createTeammate } from "../teamAgents";
import { PERMISSION_OPTIONS, permissionOf, type PermissionChoice } from "../lib/permission";
import { PermissionPicks, applyPermission } from "../permissionPicks";
import { MemberRow, TeamFoot } from "../team";
import { nextMember, type Member } from "../lib/team";
import { useNodePlugins } from "../nodes";
import { InlineNeeds } from "../inlineask";
import { canReset, failureText, isExhausted, resetBody } from "../lib/continuation";
import { useSideSlot } from "./Session";
import "../work.css";
import styles from "./RunSide.module.css";

/* ---- Words ------------------------------------------------------------------------------- */

export { stClass, taskWord, type Tone, type Word } from "../lib/taskWord";
import { stClass, taskWord, type Word } from "../lib/taskWord";

/** Whether a round's result still has to be merged by the person. */
export const awaitsLanding = (run: Run) => run.status === "completed" && !run.landed && !run.in_place && !run.nothing_to_land;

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
      return { word: "完成", tone: "ok", detail: run.landed ? `已经在 ${run.base_branch} 上` : run.nothing_to_land ? "没有改动" : run.in_place ? "改动已直接写在文件夹里" : "完成" };
    case "failed":
      return { word: "失败", tone: "back", detail: run.note ?? "失败" };
    case "cancelled":
      return { word: "取消", tone: "off", detail: "已取消" };
  }
}

/**
 * The round's word for the header: only 在做, 等你 and 失败. A round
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

/** Who does a task: the teammate it was given to (an old execution session's task: the teammate it ran for). */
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
      const who = doerOf(task, agents);
      // The task is a segment of its teammate's own conversation: open that, at the segment.
      // One an old execution session did has none; its details open instead.
      const href = who && task.runs?.some((r) => r.agent === who.id) ? `#/s/${encodeURIComponent(who.id)}/segment/${encodeURIComponent(task.id)}` : `#/runs/${run.id}/tasks/${task.id}`;
      return { key: task.id, title: task.title, word, who, href, tip };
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

/** Explicit 1-click button to cancel an active project run with immediate optimistic feedback. */
export function StopRunButton({
  run,
  compact = false,
  onStopped,
  onError,
}: {
  run: Run;
  compact?: boolean;
  onStopped?: () => void;
  onError?: (message: string) => void;
}) {
  const stopping = useStoppingRun(run.id);
  const [error, setError] = useState<string>();
  if (!isRunActive(run.status)) return null;

  async function stop() {
    if (stopping) return;
    setError(undefined);
    try {
      await stopProjectRun(run.id);
      onStopped?.();
    } catch (err) {
      const msg = errorText(err);
      setError(msg);
      onError?.(msg);
    }
  }

  return (
    <button
      type="button"
      className={compact ? "ghost small danger" : "v3-btn danger"}
      disabled={stopping}
      onClick={() => void stop()}
      title={error ?? "立即停止这一轮项目及所有队员任务"}
    >
      {stopping ? "正在停止…" : "停止项目"}
    </button>
  );
}

/**
 * The top of the side, two small lines: the round picker (the header's 侧栏 button folds the
 * side away), then 「3 / 5 完成」 and one thin tick per row in its state's colour.
 */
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
          <div className="ca-work-ticks" style={{ gridTemplateColumns: `repeat(${lines.length}, minmax(0, 1fr))` }}>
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
 * 「Leader 停下了」: the hub woke the Leader as often as it may and the round still stands.
 * 继续 hands the allowance out again; nothing else about the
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
 * The same side where it opens over the conversation (a phone, a narrow window): as compact as
 * the wide one, with one line that says where the round stands, no fold button (the drawer
 * closes itself), and the first tasks, each opening its task. What waits on the person stands
 * above the conversation already (RunNeeds place="top").
 */
function NarrowSide({ run, tasks, agents, lines, picker, selected }: { run: Run; tasks: Task[]; agents?: Agent[]; lines: Line[]; picker?: ReactNode; selected?: string }) {
  const [all, setAll] = useState(false);
  const [cancelError, setCancelError] = useState<string>();
  useEffect(() => setCancelError(undefined), [run.id, run.status]);
  const word = runWord(run, tasks);
  const shown = all ? lines : lines.slice(0, NARROW_TASKS);
  return (
    <div className="ca-work-side narrow">
      <Progress lines={lines} picker={picker} stop={<StopRunButton run={run} compact onError={setCancelError} />} />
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
      <RoundSettings run={run} />
      <TeamPanel workId={run.work_id} team={run.config.team} worker={run.config.worker} repo={run.repo} lead={run.planner} agents={agents} resetKey={run.id} />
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
  const [cancelError, setCancelError] = useState<string>();
  useEffect(() => setCancelError(undefined), [run.id, run.status]);
  const lines = linesOf(run, tasks, agents);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;
  if (narrow) return <NarrowSide run={run} tasks={tasks} agents={agents} lines={lines} picker={picker} selected={selected} />;
  return (
    <div className="ca-work-side">
      <Progress lines={lines} picker={picker} stop={<StopRunButton run={run} compact onError={setCancelError} />} />
      {cancelError && (
        <p className="ca-work-foot-err" role="alert" title={cancelError}>
          {cancelError}
        </p>
      )}
      <RunNeeds run={run} asks={asks} agents={agents} place="side" />
      <TaskLines lines={lines} selected={selected} />
      <RoundSettings run={run} />
      <TeamPanel workId={run.work_id} team={run.config.team} worker={run.config.worker} repo={run.repo} lead={run.planner} agents={agents} resetKey={run.id} />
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
  const label = `${lines.length > 0 ? `进度 ${done}/${lines.length}` : "进度"}${you ? " · 等你" : ""}`;
  return (
    // `inline`: in the header, under the title, in place of the Leader's name: the progress costs
    // no row of its own on a phone.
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
 * 设置, at the foot of the side: whether a plan waits for the person's
 * approval, and whether a finished round waits for them to merge it. A change is saved at once on
 * this round (the rounds after it start from it); a failure says so right there.
 */
function RoundSettings({ run }: { run: Run }) {
  // What was last saved shows at once; it follows the run again when the run itself changes.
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
      const res = await api.updateRunPolicy(run.id, { reset_attempts: false, ...body });
      setPolicy(res.run.config.policy);
    } catch (err) {
      setError(failureText(err instanceof ApiError ? err.status : 0, errorText(err)));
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
        <span title={land === "auto" ? `做完 Leader 自己合并到 ${run.base_branch}` : land === "pr" ? "做完 Leader 开一个 PR" : `做完等你合并到 ${run.base_branch}`}>合并</span>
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

/**
 * 团队, under 设置: who a work group's tasks go to. Each teammate's model and effort change at once
 * (`setModel`); another vendor or login is a new agent that takes the old one's place; adding and
 * removing change the team (`PUT /v1/works/{id}/team`). At least one teammate stays.
 */
export function TeamPanel({
  workId,
  team,
  worker,
  repo,
  lead,
  agents,
  resetKey,
  onChanged,
  spend,
}: {
  workId?: string | null;
  /** The team's agent ids, in order. */
  team: string[];
  /** The worker tasks start from, when the team has a round. */
  worker?: string;
  /** Where a new teammate works. */
  repo: string;
  /** The conversation's own agent: a new teammate starts out like it while the team is empty. */
  lead?: string;
  agents?: Agent[];
  resetKey: string;
  /** Called once a change reached the hub, for a page that does not follow it by itself. */
  onChanged?: () => void;
  /** What the conversation spent, its teammates included. */
  spend?: number | null;
}) {
  const plugins = useNodePlugins();
  const [permBusy, setPermBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [confirmedIds, setConfirmedIds] = useState<string[] | null>(null);
  const [localAgents, setLocalAgents] = useState<Record<string, Agent>>({});
  const [pendingAdds, setPendingAdds] = useState<{ tempId: string; member: Member }[]>([]);
  const [pendingRemoves, setPendingRemoves] = useState<string[]>([]);
  const [pendingMembers, setPendingMembers] = useState<Record<string, Member>>({});
  const [busyIds, setBusyIds] = useState<string[]>([]);
  // The 队员权限 last picked here: shown until every teammate has it, and what a teammate added
  // or swapped in afterwards starts with.
  const [picked, setPicked] = useState<PermissionChoice>();

  const teamKey = team.join("\u0000");
  const latestIdsRef = useRef<string[]>(team);
  const queueRef = useRef(Promise.resolve());
  const inFlightOpsRef = useRef(0);

  useEffect(() => {
    setPicked(undefined);
    setConfirmedIds(null);
    setLocalAgents({});
    setPendingAdds([]);
    setPendingRemoves([]);
    setPendingMembers({});
    setBusyIds([]);
    setError(undefined);
    latestIdsRef.current = team;
  }, [resetKey]);

  useEffect(() => {
    if (inFlightOpsRef.current === 0) {
      latestIdsRef.current = team;
      setConfirmedIds(null);
    }
  }, [teamKey]);

  if (!workId || !agents) return null;

  const findAgent = (id: string) => localAgents[id] ?? agents.find((a) => a.id === id);
  const baseIds = confirmedIds ?? team;
  const visibleIds = baseIds.filter((id) => !pendingRemoves.includes(id));
  const members = visibleIds.map(findAgent).filter((a): a is Agent => !!a);
  // No teammate yet (a group started without one): its tasks go to copies of the Leader, one at
  // a time, and the first one added starts out like the Leader.
  const like = members[members.length - 1] ?? findAgent(lead ?? "");
  if (!like) return null;

  const enqueueTeam = (work: () => Promise<void>) => {
    inFlightOpsRef.current++;
    const next = queueRef.current.then(work, work).finally(() => {
      inFlightOpsRef.current = Math.max(0, inFlightOpsRef.current - 1);
    });
    queueRef.current = next;
    return next;
  };

  /** A new teammate like `member`: the permission picked here, else the one `like` has. */
  const makeMate = (member: Member, likeAgent: Agent) =>
    picked === undefined ? createTeammate(member, repo, likeAgent) : createAgentOn("worker", member, repo, member.effort || undefined, picked, member.speed || undefined);

  /** The team as ids, then the hub's answer; the worker stays as it is while that member does. */
  const setTeam = (ids: string[], swap?: { from: string; to: string }) => {
    const nextWorker = swap && worker === swap.from ? swap.to : worker && ids.includes(worker) ? worker : ids[0];
    return api.setWorkTeam(workId!, { members: ids, worker: nextWorker });
  };

  const change = (agent: Agent, next: Member) => {
    setError(undefined);
    setPendingMembers((prev) => ({ ...prev, [agent.id]: next }));
    setBusyIds((prev) => (prev.includes(agent.id) ? prev : [...prev, agent.id]));
    const was = memberOf(agent);
    if (next.plugin === was.plugin && (next.account ?? "") === (was.account ?? "")) {
      void api.setModel(agent.id, next.model, next.effort, next.speed ?? "")
        .then((updated) => {
          upsertAgentInCache(updated);
          setLocalAgents((prev) => ({ ...prev, [updated.id]: updated }));
          onChanged?.();
        })
        .catch((err) => setError(errorText(err)))
        .finally(() => {
          setPendingMembers((prev) => {
            const copy = { ...prev };
            delete copy[agent.id];
            return copy;
          });
          setBusyIds((prev) => prev.filter((id) => id !== agent.id));
        });
      return;
    }
    const createPromise = makeMate(next, agent);
    void enqueueTeam(async () => {
      try {
        const made = await createPromise;
        upsertAgentInCache(made);
        setLocalAgents((prev) => ({ ...prev, [made.id]: made }));
        const nextIds = latestIdsRef.current.map((id) => (id === agent.id ? made.id : id));
        latestIdsRef.current = nextIds;
        const updatedWork = await setTeam(nextIds, { from: agent.id, to: made.id });
        patchWorkInCache(updatedWork);
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        setError(errorText(err));
      } finally {
        setPendingMembers((prev) => {
          const copy = { ...prev };
          delete copy[agent.id];
          return copy;
        });
        setBusyIds((prev) => prev.filter((id) => id !== agent.id));
      }
    });
  };

  const add = () => {
    setError(undefined);
    const currentMembers = [...members.map(memberOf), ...pendingAdds.map((p) => p.member)];
    const memberSpec = nextMember(currentMembers, memberOf(like));
    const tempId = `pending-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setPendingAdds((prev) => [...prev, { tempId, member: memberSpec }]);
    const createPromise = makeMate(memberSpec, like);
    void enqueueTeam(async () => {
      try {
        const made = await createPromise;
        upsertAgentInCache(made);
        setLocalAgents((prev) => ({ ...prev, [made.id]: made }));
        const nextIds = latestIdsRef.current.includes(made.id) ? latestIdsRef.current : [...latestIdsRef.current, made.id];
        latestIdsRef.current = nextIds;
        const updatedWork = await setTeam(nextIds);
        patchWorkInCache(updatedWork);
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        setError(errorText(err));
      } finally {
        setPendingAdds((prev) => prev.filter((p) => p.tempId !== tempId));
      }
    });
  };

  const remove = (agent: Agent) => {
    setError(undefined);
    setPendingRemoves((prev) => (prev.includes(agent.id) ? prev : [...prev, agent.id]));
    void enqueueTeam(async () => {
      const prevIds = latestIdsRef.current;
      const nextIds = prevIds.filter((id) => id !== agent.id);
      latestIdsRef.current = nextIds;
      try {
        const updatedWork = await setTeam(nextIds);
        patchWorkInCache(updatedWork);
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        latestIdsRef.current = prevIds;
        setError(errorText(err));
      } finally {
        setPendingRemoves((prev) => prev.filter((id) => id !== agent.id));
      }
    });
  };

  // 队员权限: one value when the teammates agree; when they do not, the picker is blank (a value
  // none of its options has, so any pick is a change) and the tooltip says who has what. A pick
  // shows at once and goes to each teammate, keeping the Claude settings it loads (the hub
  // clears `setting_sources` when the request leaves it out).
  const perms = members.map(permissionOf);
  const pending = picked !== undefined && !error && (permBusy || perms.some((p) => p !== picked));
  const mixed = !pending && new Set(perms).size > 1;
  const permWord = (p: PermissionChoice) => PERMISSION_OPTIONS.find((o) => o.value === p)?.short ?? "";
  const shown: PermissionChoice = pending ? picked : mixed ? ("mixed" as unknown as PermissionChoice) : (perms[0] ?? null);
  const setPermission = (p: PermissionChoice) => {
    setPicked(p);
    setPermBusy(true);
    setError(undefined);
    void Promise.all(members.map((a) => applyPermission(a, p)))
      .then(() => onChanged?.())
      .catch((err) => setError(errorText(err)))
      .finally(() => setPermBusy(false));
  };
  const permTitle = `${mixed ? `不一致：${members.map((a, i) => `${displayName(a)} ${permWord(perms[i])}`).join("，")}。` : ""}空闲的队员下次启动生效，忙的做完这次再生效；之后加的队员也用它`;

  return (
    <section className="ca-work-set ca-work-team" aria-label="团队">
      {members.length > 0 && (
        <div className="ca-work-set-row">
          <span title={permTitle}>
            队员权限{mixed && <span className="dim"> · 不一致</span>}
          </span>
          <PermissionPicks
            variant="compact"
            label="队员权限"
            value={shown}
            onChange={setPermission}
            disabled={permBusy}
            plugin={members.some((a) => a.plugin === "cursor") ? "cursor" : members[0]?.plugin}
          />
        </div>
      )}
      <div className="ca-work-set-row">
        <span>团队</span>
      </div>
      {members.map((a) => (
        <MemberRow
          key={a.id}
          plugins={plugins.data}
          value={pendingMembers[a.id] ?? memberOf(a)}
          who={
            <>
              <a className={styles.member} href={sessionHref(a)} title={`打开 ${displayName(a)} 的对话`}>
                <Avatar agent={a} size={18} />
                <span className="truncate">{displayName(a)}</span>
              </a>
            </>
          }
          disabled={busyIds.includes(a.id)}
          onChange={(next) => change(a, next)}
          onRemove={members.length > 1 ? () => remove(a) : undefined}
        />
      ))}
      {pendingAdds.map((p) => (
        <MemberRow
          key={p.tempId}
          plugins={plugins.data}
          value={p.member}
          who={
            <span className={styles.member} title="正在加入团队…">
              <span className="truncate muted">添加中…</span>
            </span>
          }
          disabled
          onChange={() => {}}
        />
      ))}
      <TeamFoot size={members.length + pendingAdds.length} onAdd={add} />
      {spend != null && (
        <div className="ca-work-set-row" title="这个对话和团队一共花了多少（各自报告的费用之和）">
          <span>对话花费</span>
          <span>${spend.toFixed(2)}</span>
        </div>
      )}
      {error && (
        <p className="ca-work-foot-err" role="alert" title={error}>
          {error}
        </p>
      )}
    </section>
  );
}
