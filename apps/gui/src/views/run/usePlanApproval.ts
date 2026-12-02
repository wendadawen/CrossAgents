import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { TaskModelPick } from "@bindings/TaskModelPick";
import { api, errorText } from "../../api";
import { useAgents } from "../../components";
import { useHubData, usePlugins } from "../../hub";
import { t } from "../../lib/i18n";
import { effortOf, prettyModel } from "../../lib/models";
import { permissionOf, type PermissionChoice } from "../../lib/permission";
import { relationText } from "../../lib/relations";
import { sessionStateKey } from "../../lib/sessionChoice";
import { isAgent } from "../../lib/text";
import { refusedTasks, unusableOf } from "../../lib/unusable";
import { applyPermission } from "../../permissionPicks";
import { renderTaskApprovalRow, type ReasoningChoice, type TeammateOption } from "./TaskRowPicks";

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
      // null keeps what the run has: its policy.
      return await api.approveRun(run.id, { policy: null, assignees, overrides: Object.keys(overrides).length ? overrides : null });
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
    const option = (a: Agent, key: string, on: boolean, onPick: () => void): TeammateOption => ({
      agent: a,
      key,
      on,
      why: whyOf(a),
      sub: teammateSub(a),
      unguarded: unguardedOf(a),
      onPick,
    });
    const options: TeammateOption[] = [
      ...(fallback && !teammates.some((a) => a.id === fallback.id) ? [option(fallback, "auto", value === "", () => set(""))] : []),
      ...teammates.map((a) => option(a, a.id, value === a.id || (value === "" && a.id === fallback?.id), () => set(a.id))),
    ];
    const who = assigneeOf(task);
    const plugin = plugins.data?.find((p) => p.name === who?.plugin);
    return renderTaskApprovalRow({
      task,
      who,
      plugin,
      setting: settingOf(task),
      perm: permOf(task),
      guardRun,
      busy,
      refusal: refused[task.key],
      title: whyOf(who) ?? "谁做这个任务",
      options,
      onReasoningChange: (choice) => setReasoning({ ...reasoning, [task.key]: choice }),
      onPermChange: (choice) => setPerms({ ...perms, [task.key]: choice }),
    });
  };
  return { pick, approve, ready: !!agents.data };
}
