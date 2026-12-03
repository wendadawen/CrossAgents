import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { TaskModelPick } from "@bindings/TaskModelPick";
import { api, errorText } from "../api";
import { applyPermission, useAgents } from "../state/agents";
import { useHubData, usePlugins } from "../state/hub";
import { t } from "./i18n";
import { effortOf, prettyModel } from "./models";
import { permissionOf, type PermissionChoice } from "./permission";
import { relationText } from "./relations";
import { sessionStateKey } from "./sessionChoice";
import { refusedTasks, unusableOf } from "./unusable";

/** A model and reasoning effort picked for one task. */
export type ReasoningChoice = { model: string | null; effort: string };

export type TeammateOption = {
  agent: Agent;
  key: string;
  on: boolean;
  why?: string;
  metadata: string;
  unguarded: boolean;
  onPick: () => void;
};

export type TaskApprovalRowProps = {
  task: PlannedTask;
  who?: Agent;
  plugin?: PluginInfo;
  setting: ReasoningChoice;
  perm: PermissionChoice;
  guardRun: boolean;
  busy: boolean;
  refusal?: string;
  title: string;
  options: TeammateOption[];
  onReasoningChange: (choice: ReasoningChoice) => void;
  onPermChange: (choice: PermissionChoice) => void;
};

/**
 * What the person settles when approving a plan: which teammate of the work group's team does
 * each task, and the model and reasoning effort it does that task on.
 */
export function usePlanApproval(run: Run, busy: boolean) {
  const agents = useAgents();
  const plugins = usePlugins();
  const candidates = useHubData(
    () => api.sessionCandidates(run.repo, run.id).then((r) => r.sessions),
    [run.repo, run.id],
    (e) => e.type.startsWith("agent.") || e.type === "run.status_changed" || e.type === "task.handed_off",
  );
  const policy = run.config.policy;
  const [picks, setPicks] = useState<Record<string, string>>({});
  const [refused, setRefused] = useState<Record<string, string>>({});
  const [reasoning, setReasoning] = useState<Record<string, ReasoningChoice>>({});
  const [perms, setPerms] = useState<Record<string, PermissionChoice>>({});

  const everyone = (agents.data ?? []).filter((agent) => agent.team_work_id === run.work_id && agent.session_domain === "team");
  const fallback = everyone.find((a) => a.id === run.config.worker);
  const teamIds = run.config.team.length ? run.config.team : [run.config.worker, run.config.reviewer].filter((id): id is string => !!id);
  const teammates = teamIds.map((id) => everyone.find((a) => a.id === id)).filter((a): a is NonNullable<typeof a> => !!a && a.id !== run.planner && !a.archived_at);
  const planned = (task: PlannedTask) => {
    const agent = task.assignee ? everyone.find((a) => a.id === task.assignee) : undefined;
    return agent ? agent.id : "";
  };
  const pickOf = (task: PlannedTask) => picks[task.key] ?? planned(task);
  const assigneeOf = (task: PlannedTask): Agent | undefined => {
    const pick = pickOf(task);
    return pick ? everyone.find((a) => a.id === pick) : fallback;
  };
  const settingOf = (task: PlannedTask): ReasoningChoice => {
    const who = assigneeOf(task);
    return reasoning[task.key] ?? { model: who?.model ?? null, effort: who ? (effortOf(who.config) ?? "") : "" };
  };
  const permOf = (task: PlannedTask): PermissionChoice => {
    if (Object.prototype.hasOwnProperty.call(perms, task.key)) return perms[task.key];
    return permissionOf(assigneeOf(task) ?? {});
  };
  const guardRun = policy.approvals === "guard";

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
      for (const task of run.plan) {
        const agent = assigneeOf(task);
        if (agent && permissionOf(agent) !== permOf(task)) await applyPermission(agent, permOf(task));
      }
      return await api.approveRun(run.id, { policy: null, assignees, overrides: Object.keys(overrides).length ? overrides : null });
    } catch (err) {
      setRefused(refusedTasks(errorText(err), run.plan.map((t) => t.key)));
      throw err;
    }
  }

  async function reject(reason: string): Promise<void> {
    await api.rejectRun(run.id, { reason });
  }

  const teammateMetadata = (a: Agent) => {
    const parts = [prettyModel(a.model ?? a.plugin)];
    const c = candidates.data?.find((s) => s.agent?.id === a.id);
    if (c) parts.push(t(sessionStateKey(c.state)));
    else if (relationText(a)) parts.push(relationText(a));
    return parts.join("，");
  };
  const whyOf = (a: Agent | undefined) => (a ? unusableOf(candidates.data?.find((s) => s.agent.id === a.id)) : undefined);
  const unguardedOf = (a: Agent | undefined) => !!a && !!candidates.data?.find((s) => s.agent.id === a.id)?.unguarded;

  const rowProps = (task: PlannedTask): TaskApprovalRowProps => {
    const value = pickOf(task);
    const forget = <T,>(prev: Record<string, T>) => {
      if (!Object.prototype.hasOwnProperty.call(prev, task.key)) return prev;
      const next = { ...prev };
      delete next[task.key];
      return next;
    };
    const set = (v: string) => {
      setPicks({ ...picks, [task.key]: v });
      setReasoning(forget);
      setPerms(forget);
      setRefused(forget);
    };
    const option = (a: Agent, key: string, on: boolean, onPick: () => void): TeammateOption => ({
      agent: a,
      key,
      on,
      why: whyOf(a),
      metadata: teammateMetadata(a),
      unguarded: unguardedOf(a),
      onPick,
    });
    const options: TeammateOption[] = [
      ...(fallback && !teammates.some((a) => a.id === fallback.id) ? [option(fallback, "auto", value === "", () => set(""))] : []),
      ...teammates.map((a) => option(a, a.id, value === a.id || (value === "" && a.id === fallback?.id), () => set(a.id))),
    ];
    const who = assigneeOf(task);
    const plugin = plugins.data?.find((p) => p.name === who?.plugin);
    return {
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
    };
  };
  return { agents: agents.data, rowProps, approve, reject, ready: !!agents.data };
}
