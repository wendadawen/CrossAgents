import { useContext, useEffect, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import { LeadStateContext, readFolded, shouldFold, writeFolded } from "../lib/endingBanner";
import type { RunDetail } from "@bindings/RunDetail";
import type { TaskSpec } from "@bindings/TaskSpec";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { RunPolicy } from "@bindings/RunPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { LandPolicy } from "@bindings/LandPolicy";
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
  agentTitle,
  ago,
  firstSentence,
  isAgent,
  relationText,
  sessionLabel,
  sessionHref,
  taskTone,
  time,
  useAgents,
  VendorMark,
} from "../components";
import { ChipMenu, type MenuItem } from "../menu";
import { sessionStateKey } from "../lib/sessionChoice";
import { onHubEvent, useHubData, type HubEvent, usePlugins } from "../hub";
import { budgetText } from "../lib/policy";
import { accountOf, effortOf, prettyModel, vendorLabel } from "../lib/models";
import { modelPickValue, parseModelPick, reasoningWorkerRequest, workerAgentRequest, workerModelGroups, workerModelLabel, workerTarget, type ReasoningChoice } from "../lib/workerModels";
import { ReasoningPicks } from "../reasoningPicks";
import { PermissionPicks, applyPermission } from "../permissionPicks";
import { configWithPermission, permissionOf, type PermissionChoice } from "../lib/permission";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import { refusedTasks, unusableOf } from "../lib/unusable";
import { TaskChanges } from "../parts";
import { RunChanges, TaskReview } from "../review";
import { useQuestions } from "../questions";
import { openInRun } from "../notices";
import { t } from "../lib/i18n";
import { wsKey } from "../workspace";
import { openTool } from "../panes";
import { RelatedLessons } from "../lessons/RunIssues";
import { useQuota } from "../lib/quotaStore";
import { SessionView } from "./Session";
import { MoreMenu, ProgressStrip, RunNeeds, RunPanels, RunSide, Seg, SettingsButton, StateWordV3, runWord, type MoreItem, type PanelKey } from "./RunSide";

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

const ACTIVE = ["planning", "awaiting_approval", "running", "paused"];

/**
 * A run is its lead's conversation (docs/tasks/W1.md §8), drawn like a work group's round
 * (docs/design/v3): a header with the title, one state word, 设置 and ⋯; beside the
 * conversation the round's side (RunSide.tsx) — progress, what needs the person, the tasks, the
 * facts. The rest — 成员, 花费明细, 详情 (branch, notes, issues, trace), 本轮设置 — slides in from
 * the right when asked for.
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
  const [panel, setPanel] = useState<PanelKey | null>(null);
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
        <div className="topbar ca-work-hdr">
          <NarrowBackButton />
          <h1 className="ca-work-title">{detail.error ? "加载失败" : "加载中…"}</h1>
        </div>
        <div className="page">
          <div className="page-inner">{detail.error && <ErrorBox error={detail.error} />}</div>
        </div>
      </>
    );
  }
  const { run, tasks } = detail.data;
  // This run's open questions and 「告诉你」 notices, and no other run's (docs/tasks/SELF.md B3).
  const asks = openInRun(questions.data?.items ?? [], run);
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  const word = runWord(run, tasks);

  const more: MoreItem[] = [
    { key: "settings", label: "本轮设置", phone: true, onPick: () => setPanel("settings") },
    ...(run.work_id
      ? [{ key: "work", label: "所属工作组", title: "这个工作组的全部轮次", onPick: () => (location.hash = `#/work/${encodeURIComponent(run.work_id!)}/${encodeURIComponent(run.id)}`) }]
      : []),
    { key: "details", label: "详情", title: "分支、目录、笔记、问题和追溯", onPick: () => setPanel("details") },
    { key: "members", label: "成员", title: "谁做了哪个任务、交接和时间线", onPick: () => setPanel("members") },
    { key: "cost", label: "花费明细", onPick: () => setPanel("cost") },
    ...(!run.in_place ? [{ key: "graph", label: "提交图", title: "在右侧工具列看这个 run 的分支和提交", onPick: () => openTool("graph") }] : []),
    { key: "sep", sep: true as const },
    {
      key: "delete",
      label: ACTIVE.includes(run.status) ? "取消并删除" : "删除",
      title: ACTIVE.includes(run.status) ? "先取消，再删除它的一切" : "删除这个 run、它的任务、agent 和工作区",
      danger: true,
      onPick: () => setDeleting(true),
    },
  ];

  const header = (
    <>
      <div className="topbar ca-work-hdr">
        <NarrowBackButton />
        <div className="ca-work-hdr-main">
          <h1 className="ca-work-title" title={run.request}>
            {run.title}
          </h1>
          <StateWordV3 word={word} className="ca-work-hdr-st" />
        </div>
        <SettingsButton onClick={() => setPanel("settings")} />
        <MoreMenu items={more} />
      </div>
      <ProgressStrip run={run} tasks={tasks} agents={agents.data} />
    </>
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

  const side = <RunSide run={run} tasks={tasks} agents={agents.data} asks={asks} selectedTask={selectedTask} onPanel={setPanel} />;

  return (
    <FileScopeProvider value={{ kind: "run", run: run.id }}>
      <SessionView key={run.planner} name={run.planner} header={header} top={top} bottom={bottom} side={side} sideLabel="进度" />
      <RunPanels panel={panel} onClose={() => setPanel(null)} run={run} tasks={tasks} agents={agents.data} onDone={detail.reload} plan={<PlanList run={run} />} />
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
  foldable = false,
}: {
  run: Run;
  closing: boolean;
  onDone: () => void;
  /** Replaces 完成 / 收尾中 as the line's title (Work names the round). */
  title?: string;
  /**
   * Work's round: a completed round folds to a small row once the lead is working again or the
   * person has written since, and stays folded if the person folded it. Run's line never folds.
   */
  foldable?: boolean;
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
  const lead = useContext(LeadStateContext);
  const canFold = foldable && run.status === "completed";
  // The person's own fold is remembered per run; 展开 for a moment is not kept.
  const [folded, setFolded] = useState(() => readFolded(run.id));
  const [peek, setPeek] = useState(false);
  const collapsed = canFold && !peek && (folded || shouldFold({ status: run.status, updatedAt: run.updated_at, activity: lead }));
  function fold() {
    writeFolded(run.id, true);
    setFolded(true);
    setPeek(false);
    setOpen(false);
  }
  // The line's gist: what the lead concluded, else where it ended.
  const gist = run.summary
    ? firstSentence(run.summary)
    : closing
      ? "任务都结束了，等主导合并和写总结"
      : landed
        ? `已合并到 ${run.base_branch}`
        : run.in_place
          ? "改动已直接写在文件夹里"
          : empty
            ? "没有改动，不用合并"
            : `结果在 ${run.branch}`;
  const heading = landable && !closing ? `可以合并到 ${run.base_branch}` : (title ?? (closing ? "收尾中" : "完成"));
  const waits = landable || closing;
  const land = landable && (
    <>
      <button type="button" className="v3-btn" disabled={busy} onClick={() => act(() => api.landRun(run.id, "squash"))} title="所有改动压成一个提交再合并">
        压缩合并
      </button>
      <button type="button" className="v3-btn primary" disabled={busy} onClick={() => act(() => api.landRun(run.id, "merge"))} title={`在 ${run.base_branch} 上生成一个合并提交`}>
        合并
      </button>
    </>
  );
  if (collapsed) {
    // The folded row keeps the way to land it: the merge buttons stay on the line.
    return (
      <div className={`ca-end folded ${landable ? "v3-ask" : ""}`}>
        <button type="button" className="ca-end-open" aria-expanded={false} onClick={() => setPeek(true)} title="展开这一轮的结果">
          <span className="ca-end-glyph" aria-hidden="true">
            ✓
          </span>
          {title ?? "完成"}
        </button>
        <span className="spacer" />
        {land}
        <ErrorBox error={error} />
      </div>
    );
  }
  return (
    <div className="ca-end-wrap">
      <div className={`ca-end ${waits ? "v3-ask" : "quiet"}`} role="status">
        <div className="q">
          <b>{heading}</b>
          <span title={run.summary ?? undefined}>{landable && !closing && title ? `${title}，${gist}` : gist}</span>
        </div>
        <button type="button" className="v3-btn" aria-expanded={open} onClick={() => setOpen(!open)}>
          {landable ? "查看改动" : "查看"}
        </button>
        {land}
        {closing && (
          <button type="button" className="v3-btn" disabled={busy} onClick={() => act(() => api.finishRun(run.id))} title="不等主导，直接结束这一轮">
            结束
          </button>
        )}
        {canFold && (
          <button type="button" className="v3-ib sm" onClick={fold} title="收成一行；需要合并时这一行仍会提示" aria-label="收起">
            <span aria-hidden="true">–</span>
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
              已合并到 <code>{run.base_branch}</code>：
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
                <span className="who-chip default" title="未指定，交给默认执行会话">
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

/** The plan as a list of tasks, specs folded away. */
function PlanList({ run }: { run: Run }) {
  return (
    <div className="plan-card">
      <PlanTasks run={run} />
    </div>
  );
}

/** A number typed into a cap field; empty means no cap. */
const capOf = (text: string) => (text.trim() ? Number(text) : null);

/**
 * What the person settles when approving a plan: how much the run does without them, who
 * does each task, and its caps (docs/tasks/W1.md §5.2). Shared by the run page's card and the
 * dock in the lead's conversation. Nothing chosen here is remembered for the next run.
 */
export function usePlanApproval(run: Run, busy: boolean) {
  const agents = useAgents();
  const plugins = usePlugins();
  const quota = useQuota();
  // What each workspace session is doing and did last, so the person can pick by it. The run
  // names the plan being settled: `unusable` follows its approvals policy, and a session this
  // machine cannot hand work to is greyed out with the hub's reason (approval.rs).
  const candidates = useHubData(
    () => api.sessionCandidates(run.repo, run.id).then((r) => r.sessions),
    [run.repo, run.id],
    (e) => e.type.startsWith("agent.") || e.type === "run.status_changed" || e.type === "task.handed_off",
  );
  const policy = run.config.policy;
  // 计划 and 合并, each 手动 / 自动; a question waits for the person unless the plan starts by
  // itself (as 半托管 / 全托管 did).
  const [planMode, setPlanMode] = useState<PlanApproval>(policy.plan_approval);
  const [landMode, setLandMode] = useState<LandPolicy>(policy.land);
  const settledPolicy = (): RunPolicy => ({ ...policy, plan_approval: planMode, land: landMode, human_ask: planMode === "auto" ? "timeout" : "allow" });
  // Per task: "" is the run's default worker, `agent:<id>` a teammate, `model:<plugin>/<model>`
  // a new worker on the model's own plugin and a login of it.
  const [picks, setPicks] = useState<Record<string, string>>({});
  /** The hub's refusal of the approval, by task key: shown on the task's own row. */
  const [refused, setRefused] = useState<Record<string, string>>({});
  const [reasoning, setReasoning] = useState<Record<string, ReasoningChoice>>({});
  /** Per task: 危险操作怎么处理, as chosen here. Absent: the assignee's own setting (a new
   * worker on a model follows the run / the default). */
  const [perms, setPerms] = useState<Record<string, PermissionChoice>>({});
  const [maxUsd, setMaxUsd] = useState(policy.budget.max_usd?.toString() ?? "");
  const [maxMinutes, setMaxMinutes] = useState(policy.budget.max_minutes?.toString() ?? "");
  const [maxTokens, setMaxTokens] = useState(policy.budget.max_tokens != null ? String(policy.budget.max_tokens / 1000) : "");
  const [maxParallel, setMaxParallel] = useState(String(run.config.max_parallel));

  const everyone = agents.data ?? [];
  const lead = everyone.find((a) => a.id === run.planner);
  const fallback = everyone.find((a) => a.id === run.config.worker);
  // The run's team and the workspace's other sessions, chats included: any session may take a
  // task (docs/AGENT-WORKSPACE.md §2.1). Not its lead, nor the conversation that started it.
  const teammates = everyone.filter(
    (a) => a.id !== run.planner && a.id !== run.origin_chat_id && !a.archived_at && (run.config.team.includes(a.id) || wsKey(a.cwd) === wsKey(run.repo)),
  );
  const accounts = quota.data?.accounts ?? [];
  const leadRef = lead ? { plugin: lead.plugin, account: accountOf(lead) } : undefined;
  // Every installed plugin's models, by family; a plugin with no signed-in login stays listed
  // but disabled, with the reason.
  const workerGroups = workerModelGroups(plugins.data ?? [], accounts, leadRef);
  const workerOptions = workerGroups.flatMap((g) => g.options);
  const planned = (task: PlannedTask) => {
    const agent = task.assignee ? everyone.find((a) => isAgent(a, task.assignee!)) : undefined;
    return agent ? `agent:${agent.id}` : "";
  };
  const pickOf = (task: PlannedTask) => picks[task.key] ?? planned(task);
  /** The agent a pick stands for: a teammate, the run's default worker, or none for a new one. */
  const assigneeOf = (task: PlannedTask): Agent | undefined => {
    const pick = pickOf(task);
    if (pick.startsWith("agent:")) return everyone.find((a) => a.id === pick.slice("agent:".length));
    return pick ? undefined : fallback;
  };
  /** The permission in force for this row: the choice made here, else its assignee's own. */
  const permOf = (task: PlannedTask): PermissionChoice => {
    if (Object.prototype.hasOwnProperty.call(perms, task.key)) return perms[task.key];
    return permissionOf(assigneeOf(task) ?? {});
  };
  /** The plugin that choice applies to: the assignee's, or the one a new worker would run on. */
  const permPluginOf = (task: PlannedTask): string | undefined =>
    assigneeOf(task)?.plugin ?? parseModelPick(pickOf(task))?.plugin ?? fallback?.plugin;
  // A guard run with a worker set to bypass: it acts without asking (approval.rs `unguarded`).
  const guardRun = policy.approvals === "guard";

  /** The worker a pick stands for: a teammate, or a new agent on the model's own plugin.
   * A new agent is made with the permission chosen for the row; `created` keeps it so a later
   * task on the same new worker can still correct the permission. */
  async function workerOf(task: PlannedTask, made: Map<string, string>, created: Map<string, Agent>, permission: PermissionChoice): Promise<string | null> {
    const pick = pickOf(task);
    const override = task.fresh || parseModelPick(pick) ? reasoning[task.key] : undefined;
    if (override) {
      const parsed = parseModelPick(pick);
      const template = pick.startsWith("agent:") ? everyone.find((a) => a.id === pick.slice(6)) : !pick ? fallback : undefined;
      const base = template ?? (parsed ? workerAgentRequest(workerTarget(parsed.plugin, parsed.model, accounts, leadRef), run.repo) : undefined);
      if (!base) throw new Error("无法确定任务执行者，请重新选择");
      const built = reasoningWorkerRequest(base, run.repo, override);
      const body = { ...built, config: configWithPermission(built.config, permission) };
      const key = JSON.stringify([pick, body]);
      const known = made.get(key);
      if (known) return known;
      const agent = await api.createAgent(body);
      created.set(agent.id, agent);
      made.set(key, agent.id);
      return agent.id;
    }
    if (!pick) return null;
    if (pick.startsWith("agent:")) return pick.slice("agent:".length);
    const parsed = parseModelPick(pick);
    if (!parsed) throw new Error(t("worker.unknownPick", { pick }));
    const known = made.get(pick);
    if (known) return known;
    // The model's plugin decides, not the lead's: a DeepSeek model belongs to the plugin that
    // offers it, and only a same-plugin worker may use the lead's login.
    const target = workerTarget(parsed.plugin, parsed.model, accounts, leadRef);
    const found = everyone.find(
      (a) => a.id !== run.planner && a.plugin === target.plugin && a.model === target.model && accountOf(a) === target.account && wsKey(a.cwd) === wsKey(run.repo),
    );
    const request = workerAgentRequest(target, run.repo);
    const agent = found ?? (await api.createAgent({ ...request, config: configWithPermission(request.config, permission) }));
    if (!found) created.set(agent.id, agent);
    made.set(pick, agent.id);
    return agent.id;
  }

  async function approve(): Promise<RunDetail> {
    setRefused({});
    const made = new Map<string, string>();
    const created = new Map<string, Agent>();
    const assignees: Record<string, string | null> = {};
    try {
      for (const task of run.plan) assignees[task.key] = await workerOf(task, made, created, permOf(task));
      // The row's choice has to reach the agent itself before the run starts; a new worker
      // already carries it in its create body, so only a difference is written here.
      for (const task of run.plan) {
        const id = assignees[task.key];
        const agent = id ? everyone.find((a) => a.id === id) ?? created.get(id) : undefined;
        if (agent && permissionOf(agent) !== permOf(task)) await applyPermission(agent, permOf(task));
      }
      const settled: RunPolicy = {
        ...settledPolicy(),
        budget: {
          max_usd: capOf(maxUsd),
          max_minutes: capOf(maxMinutes),
          max_tokens: maxTokens.trim() ? Math.round(Number(maxTokens) * 1000) : null,
        },
      };
      return await api.approveRun(run.id, {
        policy: settled,
        max_parallel: run.in_place ? null : capOf(maxParallel),
        assignees,
      });
    } catch (err) {
      // A task the hub will not assign (`task "a": Cursor: ...`): its reason goes on that row.
      setRefused(refusedTasks(errorText(err), run.plan.map((t) => t.key)));
      throw err;
    }
  }

  /** "Glm 5.3 Flash · 空闲 · run "…" #a (done)"; only the model when the hub says nothing. */
  const teammateSub = (a: Agent) => {
    const parts = [prettyModel(a.model ?? a.plugin)];
    const c = candidates.data?.find((s) => s.agent?.id === a.id);
    if (c) {
      parts.push(t(sessionStateKey(c.state)));
      if (c.last_execution) parts.push(c.last_execution);
    } else if (relationText(a)) parts.push(relationText(a));
    return parts.join(" · ");
  };
  const autoLabel = `自动${fallback ? ` · ${sessionLabel(fallback)}` : ""}`;
  /** Why the hub says this session cannot take work in this run, if it says so. */
  const whyOf = (a: Agent | undefined) => (a ? unusableOf(candidates.data?.find((s) => s.agent.id === a.id)) : undefined);
  /** `SessionCandidate.unguarded`: it was set to bypass, so this guard run lets it act unchecked. */
  const unguardedOf = (a: Agent | undefined) => !!a && !!candidates.data?.find((s) => s.agent.id === a.id)?.unguarded;
  const unguardedMark = (
    <span className="chip small warn" title="在这次 run 里不经确认：危险操作直接执行，不会先问你">
      不经确认
    </span>
  );

  const pick = (task: PlannedTask) => {
    const value = pickOf(task);
    const selectedModel = parseModelPick(value);
    const offered = new Set((plugins.data ?? []).flatMap((p) => reasoningModels(p.name, p.models, selectedModel?.plugin === p.name ? selectedModel.model : undefined).map((m) => modelPickValue(p.name, m))));
    const set = (v: string) => {
      setPicks({ ...picks, [task.key]: v });
      setReasoning((prev) => { const next = { ...prev }; delete next[task.key]; return next; });
      // Another assignee means its own permission, not the one just picked for the last one.
      setPerms((prev) => {
        if (!Object.prototype.hasOwnProperty.call(prev, task.key)) return prev;
        const next = { ...prev };
        delete next[task.key];
        return next;
      });
      // Choosing again is the fix: the hub's refusal of the old pick has nothing left to say.
      setRefused((prev) => {
        if (!(task.key in prev)) return prev;
        const next = { ...prev };
        delete next[task.key];
        return next;
      });
    };
    const autoWhy = whyOf(fallback);
    const teammateItems = teammates.map((a): MenuItem => {
      const why = whyOf(a);
      return {
        kind: "item",
        key: `agent:${a.id}`,
        label: (
          <span title={why}>
            {sessionLabel(a)}
            {unguardedOf(a) && <> {unguardedMark}</>}
          </span>
        ),
        // Greyed out and unselectable, with the reason where the model and state would be.
        sub: why ? <span title={why}>{why}</span> : teammateSub(a),
        subDir: "ltr",
        icon: <Avatar agent={a} size={18} />,
        on: value === `agent:${a.id}`,
        disabled: !!why,
        onPick: () => set(`agent:${a.id}`),
      };
    });
    const items: MenuItem[] = [
      {
        kind: "item",
        key: "auto",
        label: (
          <span title={autoWhy}>
            {autoLabel}
            {unguardedOf(fallback) && <> {unguardedMark}</>}
          </span>
        ),
        sub: autoWhy ? <span title={autoWhy}>{autoWhy}</span> : "默认 worker",
        subDir: "ltr",
        icon: fallback ? <Avatar agent={fallback} size={18} /> : undefined,
        on: value === "",
        disabled: !!autoWhy,
        onPick: () => set(""),
      },
      ...(teammates.length ? [{ kind: "header", key: "h-team", label: "队友" } satisfies MenuItem] : []),
      ...teammateItems,
      ...workerGroups.flatMap((group): MenuItem[] => [
        { kind: "header", key: `h-${group.key}`, label: t("plan.newWorkerFamily", { family: group.label }) },
        ...group.options.filter((o) => offered.has(modelPickValue(o.plugin, o.model))).map((option): MenuItem => {
          const v = modelPickValue(option.plugin, option.model);
          return {
            kind: "item",
            key: v,
            label: usesVariantReasoning(option.plugin) ? `${prettyModel(cursorMode(option.model).base)} · ${vendorLabel(option.plugin)}` : workerModelLabel(option, workerOptions, accounts),
            sub: option.blocked ? t(option.blocked.key) : option.model,
            ...(option.blocked ? { subDir: "ltr" as const } : {}),
            icon: <VendorMark plugin={option.plugin} size={14} />,
            on: value === v,
            disabled: !!option.blocked,
            onPick: () => set(v),
          };
        }),
      ]),
    ];
    // The trigger shows the pick: a teammate's face and name, a new model's vendor and model.
    const chosen = value.startsWith("agent:") ? everyone.find((a) => a.id === value.slice("agent:".length)) : undefined;
    const model = parseModelPick(value);
    const option = model && workerOptions.find((o) => o.plugin === model.plugin && o.model === model.model);
    const template = chosen ?? (!value ? fallback : undefined);
    const plugin = plugins.data?.find((p) => p.name === (model?.plugin ?? template?.plugin));
    const setting = reasoning[task.key] ?? { model: model?.model ?? template?.model ?? null, effort: template ? effortOf(template.config) ?? "" : "" };
    const icon = chosen ? (
      <Avatar agent={chosen} size={16} />
    ) : model ? (
      <VendorMark plugin={model.plugin} size={14} />
    ) : fallback ? (
      <Avatar agent={fallback} size={16} />
    ) : undefined;
    const label = chosen ? sessionLabel(chosen) : model ? usesVariantReasoning(model.plugin) ? `${prettyModel(cursorMode(model.model).base)} · ${vendorLabel(model.plugin)}` : (option ? workerModelLabel(option, workerOptions, accounts) : prettyModel(model.model)) : autoLabel;
    const chosenWhy = whyOf(template);
    // The hub's reason for refusing this task, read off the failed approval's message.
    const refusal = refused[task.key];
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
        <ChipMenu icon={icon} label={label} title={chosenWhy ?? "执行者"} items={items} align="right" searchable menuClassName="who-pick-menu" />
        {/* 危险操作怎么处理, for this task's assignee; a guard run with bypass says so here. */}
        <PermissionPicks
          variant="compact"
          label="这个任务执行者的权限"
          value={permOf(task)}
          onChange={(choice) => setPerms({ ...perms, [task.key]: choice })}
          plugin={permPluginOf(task)}
          disabled={busy}
        />
        {guardRun && permOf(task) === "bypass" && unguardedMark}
        {refusal && (
          <span className="plan-refused" title={refusal} role="alert">
            <span className="chip small danger">hub 拒绝</span>
            <span className="plan-refused-text">{refusal}</span>
          </span>
        )}
        {task.fresh || model ? <ReasoningPicks plugin={plugin} model={setting.model} effort={setting.effort} onChange={(model, effort) => setReasoning({ ...reasoning, [task.key]: { model, effort } })} />
          : <span className="small muted" title="该任务复用原会话及其推理设置，可在原会话的输入框旁调整">沿用会话推理设置</span>}
      </span>
    );
  };
  const capsText = budgetText({ max_usd: capOf(maxUsd), max_minutes: capOf(maxMinutes), max_tokens: maxTokens.trim() ? Number(maxTokens) * 1000 : null });

  const manual: { key: string; label: string }[] = [
    { key: "manual", label: "手动" },
    { key: "auto", label: "自动" },
  ];
  // 本轮设置 on the plan card: one line each, the explanations in the titles (docs/design/v3).
  const settings = (
    <div className="plan-settings ca-plan-set">
      <div className="ca-work-row">
        <span className="ca-work-row-l">
          <span className="v3-tip" title="手动：计划等你批准后才开始；以后重拆的计划也一样。自动：直接开工，问题 30 分钟没回就按默认。">
            计划
          </span>
        </span>
        <Seg<string> label="计划" value={planMode === "auto" ? "auto" : "manual"} options={manual} disabled={busy} onChange={(v) => { setPlanMode(v === "auto" ? "auto" : "required"); setRefused({}); }} />
      </div>
      <div className="ca-work-row">
        <span className="ca-work-row-l">
          <span className="v3-tip" title={`手动：完成后由你合并到 ${run.base_branch}。自动：主导自己合并。`}>合并</span>
        </span>
        <Seg<string>
          label="合并"
          value={landMode}
          options={landMode === "pr" ? [...manual, { key: "pr", label: "PR" }] : manual}
          disabled={busy}
          onChange={(v) => { setLandMode(v as LandPolicy); setRefused({}); }}
        />
      </div>
      {!run.in_place && (
        <div className="ca-work-row">
          <label className="ca-work-row-l" htmlFor={`par-${run.id}`}>
            <span className="v3-tip" title="同时进行的任务数">并发</span>
          </label>
          <input id={`par-${run.id}`} type="number" min={1} value={maxParallel} disabled={busy} onChange={(e) => setMaxParallel(e.target.value)} />
        </div>
      )}
      <div className="ca-work-row">
        <label className="ca-work-row-l" htmlFor={`usd-${run.id}`}>
          <span className="v3-tip" title={`花到这个数就暂停，等你决定；空着是不限。${capsText ? `现在：${capsText}` : ""}`}>预算</span>
        </label>
        <input id={`usd-${run.id}`} type="number" min={0} step="0.5" value={maxUsd} disabled={busy} onChange={(e) => setMaxUsd(e.target.value)} placeholder="不限" aria-label="预算（美元）" />
      </div>
      <details className="ca-plan-more">
        <summary>上限</summary>
        <div className="ca-work-row">
          <label className="ca-work-row-l" htmlFor={`min-${run.id}`}>时长</label>
          <input id={`min-${run.id}`} type="number" min={1} value={maxMinutes} disabled={busy} onChange={(e) => setMaxMinutes(e.target.value)} placeholder="不限" title="分钟" />
        </div>
        <div className="ca-work-row">
          <label className="ca-work-row-l" htmlFor={`tok-${run.id}`}>Token</label>
          <input id={`tok-${run.id}`} type="number" min={1} value={maxTokens} disabled={busy} onChange={(e) => setMaxTokens(e.target.value)} placeholder="不限" title="千" />
        </div>
      </details>
    </div>
  );

  return { pick, settings, approve, ready: !!agents.data };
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
            <span className="spacer" />
            <a className="small" href={`#/runs/${detail.data!.run.id}/tasks/${task.id}`}>
              {detail.data!.run.title}
            </a>
          </div>
          <h3 style={{ marginTop: 10 }}>{task.title}</h3>
          <dl className="kv small">
            <dt>执行</dt>
            <dd>
              {task.assignee ? <a href={sessionHref(task.assignee)}>{agentName(agents.data, task.assignee)}</a> : "—"}
              {isEscalated(task) && <span className="chip warn" style={{ marginLeft: 6 }}>已升级</span>}
            </dd>
            {task.reviewer && (
              <>
                <dt>审查</dt>
                <dd>
                  <a href={sessionHref(task.reviewer)}>{agentName(agents.data, task.reviewer)}</a>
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
          {task.worktree && !detail.data!.run.in_place && (
            <Section title="审查">
              <TaskReview run={detail.data!.run} task={task} />
            </Section>
          )}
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
