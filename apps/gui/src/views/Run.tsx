import { useEffect, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { TaskSpec } from "@bindings/TaskSpec";
import type { PlannedTask } from "@bindings/PlannedTask";
import { replaceNavigate } from "../router";
import { NarrowBackButton } from "../shell/BackButton";
import { api, errorText } from "../api";
import { DeleteRunDialog } from "../deleteRun";
import { HandoffChain, isEscalated } from "../handoff";
import { TaskRuns } from "../attempts";
import {
  Avatar,
  ErrorBox,
  FileScopeProvider,
  List,
  Prose,
  StatusChip,
  agentLine,
  agentName,
  displayName,
  agentTitle,
  ago,
  firstSentence,
  isAgent,
  relationText,
  sessionLabel,
  sessionHref,
  shownAgentId,
  taskTone,
  time,
  useAgents,
  VendorMark,
} from "../components";
import { ChipMenu, type MenuItem } from "../menu";
import { sessionStateKey } from "../lib/sessionChoice";
import { onHubEvent, useHubData, type HubEvent, usePlugins } from "../hub";
import { effortOf, prettyModel, vendorLabel } from "../lib/models";
/** A model and reasoning effort picked for one task. */
type ReasoningChoice = { model: string | null; effort: string };
import type { PluginInfo } from "@bindings/PluginInfo";
import type { TaskModelPick } from "@bindings/TaskModelPick";
import { useModelChoices } from "../modelChoices";
import { ReasoningPicks } from "../reasoningPicks";
import { PermissionPicks, applyPermission } from "../permissionPicks";
import { permissionOf, type PermissionChoice } from "../lib/permission";
import { refusedTasks, unusableOf } from "../lib/unusable";
import { TaskChanges } from "../parts";
import { RunChanges } from "../review";
import { useQuestions } from "../questions";
import { waitingInRun } from "../notices";
import { t } from "../lib/i18n";
import { openTool } from "../panes";
import { RelatedLessons } from "../lessons/RunIssues";
import { SessionView, type HeaderMenuItem } from "./Session";
import { ProgressStrip, RunNeeds, RunSide, headWord } from "./RunSide";
import { WorkView } from "./Work";

function concerns(runId: string, e: HubEvent): boolean {
  switch (e.type) {
    case "run.continuation_changed":
    case "run.status_changed":
    case "run.plan_submitted":
      return e.data.id === runId;
    case "task.status_changed":
    case "task.checked":
    case "task.rerouted":
    case "task.handed_off":
    // A retry says so in the task's progress and adds a run to it (multica §2.5).
    case "task.progress":
      return e.data.run_id === runId;
    default:
      return false;
  }
}

export function useRun(runId: string) {
  return useHubData(() => api.getRun(runId), [runId], (e) => concerns(runId, e));
}


/**
 * A run is its Leader's conversation. A round of a work group is shown as
 * that work group's page, on this round, so the two never differ; the route stays, so a task
 * opened from it still opens beside it. A run on its own gets the same page without the round
 * picker: the Leader's header with the run's title, the round's side, 设置 / 看改动 / 删除 in ⋯.
 */
export function RunView({
  runId,
  selectedTask,
  confirmDelete,
}: {
  runId: string;
  selectedTask?: string;
  confirmDelete?: boolean;
}) {
  const detail = useRun(runId);
  const agents = useAgents();
  const [deleting, setDeleting] = useState(false);
  // What waits on the person here, like the strip above the composer: it also stands where it
  // happened, in the timeline (docs/research/magpie-lancer.md §2.6).
  const questions = useQuestions();

  // `#/runs/<id>/delete` opens the confirmation (a link the person can be sent; also how the
  // mock previews show the dialog).
  useEffect(() => {
    if (confirmDelete) setDeleting(true);
  }, [confirmDelete]);
  // The run this page shows was deleted (here or from another window): there is nothing left
  // to look at.
  useEffect(() => {
    const off = onHubEvent((e) => {
      if (e.type === "run.deleted" && e.data.run_id === runId) replaceNavigate();
    });
    return off;
  }, [runId]);

  if (!detail.data) {
    return (
      <>
        <div className="topbar">
          <NarrowBackButton />
          <span className="title">{detail.error ? "加载失败" : "加载中…"}</span>
        </div>
        <div className="page">
          <div className="page-inner">{detail.error && <ErrorBox error={detail.error} />}</div>
        </div>
      </>
    );
  }
  const { run, tasks } = detail.data;
  if (run.work_id && !deleting) return <WorkView workId={run.work_id} roundId={run.id} selectedTask={selectedTask} />;
  // What this run waits on the person for, and no other run's (docs/tasks/SELF.md B3).
  const asks = waitingInRun(questions.data?.items ?? [], run);
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));

  const menu: HeaderMenuItem[] = [
    ...(!run.in_place ? [{ key: "graph", label: "看改动", sub: "在右侧看这一轮的分支和提交", icon: "branch" as const, onPick: () => openTool("graph") }] : []),
  ];
  const title = (
    <span className="title ca-chat-title" title={run.request}>
      {run.title}
    </span>
  );

  // Without the side beside the conversation, what needs the person stands above it.
  const top = (
    <div className="run-head">
      <RunNeeds run={run} asks={asks} agents={agents.data} place="top" />
      <ErrorBox error={detail.error} />
    </div>
  );

  const bottom =
    run.status === "completed" || (run.status === "running" && allEnded) ? <Ending run={run} closing={run.status === "running"} onDone={detail.reload} /> : undefined;

  const side = <RunSide run={run} tasks={tasks} agents={agents.data} asks={asks} selectedTask={selectedTask} />;

  return (
    <FileScopeProvider value={{ kind: "run", run: run.id }}>
      <SessionView
        key={run.planner}
        name={run.planner}
        head={{ title, loadingTitle: run.title, state: headWord(run, tasks), menu, below: <ProgressStrip run={run} tasks={tasks} agents={agents.data} /> }}
        top={top}
        bottom={bottom}
        side={side}
        sideLabel="这一轮"
      />
      {deleting && (
        <DeleteRunDialog
          detail={detail.data}
          onClose={() => {
            setDeleting(false);
            if (confirmDelete) replaceNavigate("runs", runId);
          }}
        />
      )}
    </FileScopeProvider>
  );
}

/**
 * The end of a run: while the lead wraps up (every task ended), or once it is done. A result
 * still to merge waits on the person, so it reads as v3's yellow bar above the composer
 * (可以合并到 main, 查看改动 / 合并); a round that needs nothing more is one quiet line. The
 * summary, where the result landed and the whole diff open under it with 查看改动 / 查看.
 */
export function Ending({
  run,
  closing,
  onDone,
  title,
}: {
  run: Run;
  closing: boolean;
  onDone: () => void;
  /** Replaces 完成 / 收尾中 as the line's title (Work names the round). */
  title?: string;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [open, setOpen] = useState(false);
  async function act(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }
  const landed = run.landed;
  // A run that only answered has nothing to land (docs/tasks/W1.md §4).
  const diff = useHubData(() => (landed || run.in_place ? Promise.resolve(undefined) : api.runDiff(run.id)), [run.id, !!landed], () => false);
  const empty = !!diff.data && !diff.data.diff.trim();
  const landable = !landed && !run.in_place && !empty;
  // The line's gist: what the lead concluded, else where it ended.
  const gist = run.summary
    ? firstSentence(run.summary)
    : closing
      ? "任务都结束了，等 Leader 合并和写总结"
      : landed
        ? `已经在 ${run.base_branch} 上`
        : run.in_place
          ? "改动已直接写在文件夹里"
          : empty
            ? "没有改动，不用合并"
            : `改动还没合并到 ${run.base_branch}`;
  const heading = title ?? (closing ? "在收尾" : "做完了");
  const waits = landable || closing;
  const land = landable && (
    <button type="button" className="v3-btn primary" disabled={busy} onClick={() => act(() => api.landRun(run.id, "merge"))} title={`把 ${run.branch} 合并到 ${run.base_branch}`}>
      合并到 {run.base_branch}
    </button>
  );
  return (
    <div className="ca-end-wrap">
      <div className={`ca-end ${waits ? "v3-ask" : "quiet"}`} role="status">
        <div className="q">
          <b>{heading}</b>
          <span title={run.summary ?? undefined}>{gist}</span>
        </div>
        <button type="button" className="v3-btn" aria-expanded={open} onClick={() => setOpen(!open)}>
          {landable ? "看改动" : "查看"}
        </button>
        {land}
        {closing && (
          <button type="button" className="v3-btn" disabled={busy} onClick={() => act(() => api.finishRun(run.id))} title="不等 Leader，直接结束这一轮">
            结束
          </button>
        )}
      </div>
      {open && (
        <div className="ca-end-detail">
          {run.in_place ? (
            <p>
              改动已直接写在 <code>{run.repo}</code>
            </p>
          ) : empty ? (
            <p>没有改动，不用合并</p>
          ) : landed ? (
            <p>
              已经在 <code>{run.base_branch}</code> 上：
              {landed.mode === "pr" ? (
                <a href={landed.reference} target="_blank" rel="noreferrer">
                  {landed.reference}
                </a>
              ) : (
                <code>{landed.reference}</code>
              )}
              <span className="ca-end-by" title={time(landed.at)}>
                {landed.by === "person" ? "你" : landed.by}，{ago(landed.at)}
              </span>
            </p>
          ) : (
            <p>
              结果在 <code>{run.branch}</code>，还没进 <code>{run.base_branch}</code>
            </p>
          )}
          {landable && <RunChanges run={run} />}
          {run.summary && <Prose text={run.summary} />}
        </div>
      )}
      <ErrorBox error={error} />
    </div>
  );
}

/** The planned tasks, each with the teammate it is assigned to; specs folded away. */
export function PlanTasks({ run, pick }: { run: Run; pick?: (task: PlannedTask) => ReactNode }) {
  const agents = useAgents();
  const byName = (name: string | null) => (name ? agents.data?.find((a) => isAgent(a, name)) : undefined);
  const fallback = agents.data?.find((a) => a.id === run.config.worker);
  return (
    <div className="tasks">
      {run.plan.map((task, i) => {
        const worker = byName(task.assignee);
        const reviewer = byName(task.reviewer);
        return (
          <div className="plan-task" key={task.key}>
            <div className="head">
              <span className="muted">{i + 1}.</span>
              <code>{task.key}</code>
              <span className="plan-title">{task.title}</span>
              {task.depends_on.length > 0 && <span className="chip">等 {task.depends_on.join(", ")}</span>}
              <span className="spacer" />
              {pick ? (
                pick(task)
              ) : worker ? (
                <Who agent={worker} />
              ) : (
                <span className="who-chip default" title="未指定，交给默认队员">
                  {fallback ? <Avatar agent={fallback} size={18} /> : null}
                  {fallback ? sessionLabel(fallback) : (task.assignee ?? "默认")}
                  <span className="muted">· 默认</span>
                </span>
              )}
              {reviewer && <Who agent={reviewer} label="审" />}
            </div>
            <details>
              <summary>规格</summary>
              <SpecView spec={task.spec} />
            </details>
          </div>
        );
      })}
    </div>
  );
}

/** A teammate as a small chip: avatar, name, what it is doing now (else its note or model). */
function Who({ agent, label }: { agent: Agent; label?: string }) {
  return (
    <a className="who-chip" href={sessionHref(agent)} title={[agentLine(agent), agent.profile?.title].filter(Boolean).join(" · ")}>
      {label && <span className="who-label">{label}</span>}
      <Avatar agent={agent} size={18} />
      {sessionLabel(agent)}
      <span className="muted">{relationText(agent) || agentTitle(agent)}</span>
    </a>
  );
}

/**
 * What the person settles when approving a plan: which teammate of the work group's team does
 * each task, and the model and reasoning effort it does that task on. Nobody is made here: a
 * pick of model or effort is the task's own override (`overrides`), for the teammate's segment
 * on that task only; when the task ends the teammate is back on its own. The run's policy is
 * kept as it is: 计划 and 合并 are changed in the work group's 设置.
 */
export function usePlanApproval(run: Run, busy: boolean) {
  const agents = useAgents();
  const plugins = usePlugins();
  // What each teammate is doing and did last, so the person can pick by it; one this machine
  // cannot hand work to is greyed out with the hub's reason (approval.rs).
  const candidates = useHubData(
    () => api.sessionCandidates(run.repo, run.id).then((r) => r.sessions),
    [run.repo, run.id],
    (e) => e.type.startsWith("agent.") || e.type === "run.status_changed" || e.type === "task.handed_off",
  );
  const policy = run.config.policy;
  /** Per task: the teammate's id, or "" for the run's default teammate. */
  const [picks, setPicks] = useState<Record<string, string>>({});
  /** The hub's refusal of the approval, by task key: shown on the task's own row. */
  const [refused, setRefused] = useState<Record<string, string>>({});
  /** Per task: the model and effort picked for it; absent, the teammate's own. */
  const [reasoning, setReasoning] = useState<Record<string, ReasoningChoice>>({});
  /** Per task: 危险操作怎么处理, as chosen here. Absent: the teammate's own setting. */
  const [perms, setPerms] = useState<Record<string, PermissionChoice>>({});

  const everyone = agents.data ?? [];
  const fallback = everyone.find((a) => a.id === run.config.worker);
  // The work group's team; a round from before teams were kept has its worker and reviewer.
  const teamIds = run.config.team.length ? run.config.team : [run.config.worker, run.config.reviewer].filter((id): id is string => !!id);
  const teammates = teamIds.map((id) => everyone.find((a) => a.id === id)).filter((a): a is Agent => !!a && a.id !== run.planner && !a.archived_at);
  const planned = (task: PlannedTask) => {
    const agent = task.assignee ? everyone.find((a) => isAgent(a, task.assignee!)) : undefined;
    return agent ? agent.id : "";
  };
  const pickOf = (task: PlannedTask) => picks[task.key] ?? planned(task);
  /** The teammate a row stands for: the one picked, else the run's default. */
  const assigneeOf = (task: PlannedTask): Agent | undefined => {
    const pick = pickOf(task);
    return pick ? everyone.find((a) => a.id === pick) : fallback;
  };
  /** The model and effort in force for this row: the ones picked here, else the teammate's own. */
  const settingOf = (task: PlannedTask): ReasoningChoice => {
    const who = assigneeOf(task);
    return reasoning[task.key] ?? { model: who?.model ?? null, effort: who ? (effortOf(who.config) ?? "") : "" };
  };
  /** The permission in force for this row: the choice made here, else its teammate's own. */
  const permOf = (task: PlannedTask): PermissionChoice => {
    if (Object.prototype.hasOwnProperty.call(perms, task.key)) return perms[task.key];
    return permissionOf(assigneeOf(task) ?? {});
  };
  // A guard run with a teammate set to bypass: it acts without asking (approval.rs `unguarded`).
  const guardRun = policy.approvals === "guard";

  /** What the row changes for its task's segment: only what differs from the teammate's own. */
  function overrideOf(task: PlannedTask): TaskModelPick | undefined {
    const choice = reasoning[task.key];
    const who = assigneeOf(task);
    if (!choice || !who || !task.fresh) return undefined;
    const pick: TaskModelPick = {};
    if (choice.model && choice.model !== who.model) pick.model = choice.model;
    if (choice.effort && choice.effort !== (effortOf(who.config) ?? "")) pick.effort = choice.effort;
    return Object.keys(pick).length ? pick : undefined;
  }

  async function approve(): Promise<RunDetail> {
    setRefused({});
    const assignees: Record<string, string | null> = {};
    const overrides: Record<string, TaskModelPick> = {};
    try {
      for (const task of run.plan) {
        assignees[task.key] = pickOf(task) || null;
        const override = overrideOf(task);
        if (override) overrides[task.key] = override;
      }
      // The row's permission is the teammate's own setting: written before the run starts.
      for (const task of run.plan) {
        const agent = assigneeOf(task);
        if (agent && permissionOf(agent) !== permOf(task)) await applyPermission(agent, permOf(task));
      }
      // null keeps what the run has: its policy and the hub's parallelism.
      return await api.approveRun(run.id, { policy: null, max_parallel: null, assignees, overrides: Object.keys(overrides).length ? overrides : null });
    } catch (err) {
      // A task the hub will not assign (`task "a": Cursor: ...`): its reason goes on that row.
      setRefused(refusedTasks(errorText(err), run.plan.map((t) => t.key)));
      throw err;
    }
  }

  /** The teammate's model and what it is doing now, for the menu. */
  const teammateSub = (a: Agent) => {
    const parts = [prettyModel(a.model ?? a.plugin)];
    const c = candidates.data?.find((s) => s.agent?.id === a.id);
    if (c) parts.push(t(sessionStateKey(c.state)));
    else if (relationText(a)) parts.push(relationText(a));
    return parts.join("，");
  };
  /** Why the hub says this teammate cannot take work in this run, if it says so. */
  const whyOf = (a: Agent | undefined) => (a ? unusableOf(candidates.data?.find((s) => s.agent.id === a.id)) : undefined);
  /** `SessionCandidate.unguarded`: it was set to bypass, so this guard run lets it act unchecked. */
  const unguardedOf = (a: Agent | undefined) => !!a && !!candidates.data?.find((s) => s.agent.id === a.id)?.unguarded;
  const unguardedMark = (
    <span className="chip small warn" title="在这一轮里不经确认：危险操作直接执行，不会先问你">
      不经确认
    </span>
  );

  const pick = (task: PlannedTask) => {
    const value = pickOf(task);
    const forget = <T,>(prev: Record<string, T>) => {
      if (!Object.prototype.hasOwnProperty.call(prev, task.key)) return prev;
      const next = { ...prev };
      delete next[task.key];
      return next;
    };
    const set = (v: string) => {
      setPicks({ ...picks, [task.key]: v });
      // Another teammate means its own model, effort and permission, not the last one's.
      setReasoning(forget);
      setPerms(forget);
      // Choosing again is the fix: the hub's refusal of the old pick has nothing left to say.
      setRefused(forget);
    };
    const item = (a: Agent, key: string, on: boolean, onPick: () => void, label = displayName(a)): MenuItem => {
      const why = whyOf(a);
      return {
        kind: "item",
        key,
        label: (
          <span title={why}>
            {label}
            {unguardedOf(a) && <> {unguardedMark}</>}
          </span>
        ),
        // Greyed out and unselectable, with the reason where the model and state would be.
        sub: why ? <span title={why}>{why}</span> : teammateSub(a),
        subDir: "ltr",
        icon: <Avatar agent={a} size={18} />,
        on,
        disabled: !!why,
        onPick,
      };
    };
    const items: MenuItem[] = [
      ...(fallback && !teammates.some((a) => a.id === fallback.id) ? [item(fallback, "auto", value === "", () => set(""))] : []),
      ...teammates.map((a) => item(a, a.id, value === a.id || (value === "" && a.id === fallback?.id), () => set(a.id))),
    ];
    const who = assigneeOf(task);
    const plugin = plugins.data?.find((p) => p.name === who?.plugin);
    const setting = settingOf(task);
    const refusal = refused[task.key];
    const label = who ? displayName(who) : t("plan.defaultTeammate");
    const icon = who ? <Avatar agent={who} size={16} /> : undefined;
    if (busy)
      return (
        <span className="who-pick">
          <button type="button" className="chip-pick" disabled>
            {icon}
            <span className="chip-label">{label}</span>
          </button>
        </span>
      );
    return (
      <span className="who-pick" data-task={task.key}>
        <ChipMenu icon={icon} label={label} title={whyOf(who) ?? "谁做这个任务"} items={items} align="right" searchable={items.length > 6} menuClassName="who-pick-menu" />
        {/* A new segment can run on another model or effort, for this task only. */}
        {task.fresh && plugin ? (
          <TaskModelPicks plugin={plugin} value={setting} onChange={(choice) => setReasoning({ ...reasoning, [task.key]: choice })} />
        ) : (
          <span className="small muted" title={t("plan.keepConversationTip")}>
            {t("plan.keepConversation")}
          </span>
        )}
        {/* 危险操作怎么处理, for this task's teammate; a guard run with bypass says so here. */}
        <PermissionPicks
          variant="compact"
          label="这个队员的权限"
          value={permOf(task)}
          onChange={(choice) => setPerms({ ...perms, [task.key]: choice })}
          plugin={who?.plugin}
          disabled={busy}
        />
        {guardRun && permOf(task) === "bypass" && unguardedMark}
        {refusal && (
          <span className="plan-refused" title={refusal} role="alert">
            <span className="chip small danger">hub 拒绝</span>
            <span className="plan-refused-text">{refusal}</span>
          </span>
        )}
      </span>
    );
  };
  return { pick, approve, ready: !!agents.data };
}

/**
 * The model and effort a task's segment runs on: the teammate's own vendor's models (another
 * vendor would be another teammate), then its reasoning levels.
 */
function TaskModelPicks({ plugin, value, onChange }: { plugin: PluginInfo; value: ReasoningChoice; onChange: (choice: ReasoningChoice) => void }) {
  const { modelMenu, chipLabel, choiceLabel } = useModelChoices([plugin]);
  const current = { plugin: plugin.name, model: value.model ?? "" };
  return (
    <>
      <ChipMenu
        className="chip-model"
        icon={<VendorMark plugin={plugin.name} size={14} />}
        label={value.model ? chipLabel(current) : vendorLabel(plugin.name)}
        title={value.model ? `这个任务用 ${choiceLabel(current)}` : "这个任务用的模型"}
        items={modelMenu(
          (c) => c.model === value.model,
          (c) => onChange({ model: c.model, effort: value.effort }),
        )}
        searchable
      />
      <ReasoningPicks plugin={plugin} model={value.model} effort={value.effort} onChange={(model, effort) => onChange({ model, effort })} />
    </>
  );
}

export function SpecView({ spec }: { spec: TaskSpec }) {
  return (
    <dl className="kv" style={{ marginTop: 8 }}>
      <dt>目标</dt>
      <dd className="pre">{spec.goal}</dd>
      <dt>允许修改</dt>
      <dd>
        <List items={spec.scope.allow} empty="不限" />
      </dd>
      {spec.scope.deny.length > 0 && (
        <>
          <dt>禁止修改</dt>
          <dd>
            <List items={spec.scope.deny} />
          </dd>
        </>
      )}
      {spec.interfaces.length > 0 && (
        <>
          <dt>接口</dt>
          <dd>
            <List items={spec.interfaces} />
          </dd>
        </>
      )}
      <dt>验收命令</dt>
      <dd>
        <List items={spec.acceptance} empty="无" />
      </dd>
      {spec.references.length > 0 && (
        <>
          <dt>参考</dt>
          <dd>
            <List items={spec.references} />
          </dd>
        </>
      )}
    </dl>
  );
}

/** A task's details: who, attempts, failure, question, review, summary, changes, checks, spec. */
export function TaskDetail({ runId, taskId }: { runId: string; taskId: string }) {
  const detail = useRun(runId);
  const agents = useAgents();
  const task = detail.data?.tasks.find((t) => t.id === taskId || t.key === taskId);

  return (
    <div className="task-detail">
      {!detail.data && (detail.error ? <ErrorBox error={detail.error} /> : <p className="muted">加载中…</p>)}
      {detail.data && !task && <ErrorBox error={`这个 run 里没有任务 ${taskId}`} />}
      {task && (
        // Paths in the task's words are its worktree's; once that is gone, the run's branch has them.
        <FileScopeProvider value={task.worktree ? { kind: "task", run: detail.data!.run.id, task: task.id } : { kind: "run", run: detail.data!.run.id }}>
          <div className="row" style={{ gap: 8 }}>
            <code>#{task.key}</code>
            <StatusChip status={task.status} tone={taskTone(task.status)} />
            {task.status === "passed" && task.report.checks.some((c) => !c.passed) && <span className="chip danger">验收未过</span>}
          </div>
          <h3 style={{ marginTop: 10 }}>{task.title}</h3>
          <dl className="kv small">
            <dt>执行</dt>
            <dd>
              {task.assignee ? <a href={sessionHref(shownAgentId(task.assignee))}>{agentName(agents.data, task.assignee)}</a> : "—"}
              {isEscalated(task) && <span className="chip warn" style={{ marginLeft: 6 }}>已升级</span>}
            </dd>
            {task.reviewer && (
              <>
                <dt>审查</dt>
                <dd>
                  <a href={sessionHref(shownAgentId(task.reviewer))}>{agentName(agents.data, task.reviewer)}</a>
                </dd>
              </>
            )}
            <dt>尝试</dt>
            <dd>
              {task.attempts}
              {task.nudges > 0 && <span className="muted"> · 提醒 {task.nudges} 次</span>}
            </dd>
            <dt>分支</dt>
            <dd>{task.branch ? <code>{task.branch}</code> : "—"}</dd>
            <dt>更新</dt>
            <dd title={time(task.updated_at)}>{ago(task.updated_at)}</dd>
          </dl>

          {/* Run count and how each run ended (multica §2.4–2.5). */}
          <TaskRuns task={task} />

          {task.handoffs.length > 0 && (
            <Section title="交接">
              <HandoffChain handoffs={task.handoffs} agents={agents.data} open={task.handoffs[task.handoffs.length - 1].id} />
            </Section>
          )}
          {task.report.failure && <Section title="失败原因">{<div className="item-error">{task.report.failure}</div>}</Section>}
          {!!task.report.related_lessons?.length && (
            <Section title="可能相关的排障记录">
              <RelatedLessons list={task.report.related_lessons} />
            </Section>
          )}
          {task.report.question && (
            <Section title="Worker 的问题">
              <div className="msg-card">
                <Prose text={task.report.question} />
              </div>
            </Section>
          )}
          {task.report.review && (
            <Section title="审查意见">
              <div className="msg-card">
                <Prose text={task.report.review} />
              </div>
            </Section>
          )}
          <Section title="Worker 总结">
            {task.report.summary ? (
              <div className="msg-card">
                <Prose text={task.report.summary} />
              </div>
            ) : (
              <p className="muted small">还没有提交。</p>
            )}
          </Section>
          {task.report.result !== undefined && (
            <details><summary>?????</summary><pre>{JSON.stringify(task.report.result, null, 2)}</pre></details>
          )}
          <TaskChanges task={task} agents={agents.data ?? []} title={(children) => <Section title="改动">{children}</Section>} />
          <Section title="验收">
            {task.report.checks.length ? (
              task.report.checks.map((check, i) => (
                <details className="check-result" key={i} open={!check.passed}>
                  <summary>
                    <span className={check.passed ? "pass" : "fail"}>{check.passed ? "✓" : "✗"}</span>
                    <code>{check.command}</code>
                    <span className="muted small">exit {check.exit_code ?? "—"}</span>
                  </summary>
                  <pre>{check.output || "（无输出）"}</pre>
                </details>
              ))
            ) : (
              <p className="muted small">还没有运行验收。</p>
            )}
          </Section>
          <Section title="规格">
            <SpecView spec={task.spec} />
          </Section>
        </FileScopeProvider>
      )}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h2>{title}</h2>
      {children}
    </section>
  );
}


/** The human's request; long ones start folded to a few lines. */
