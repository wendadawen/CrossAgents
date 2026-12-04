import type { ReactNode } from "react";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { RunDetail } from "@bindings/RunDetail";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { Work } from "@bindings/Work";
import { ApiError, api, errorText } from "../../api";
import { patchWorkInCache, upsertAgentInCache, useHubInfo, usePlugins } from "../../state/hub";
import { failureText, resetBody } from "../../lib/continuation";
import { useOperation } from "../../lib/features";
import { permissionEditAccess } from "../../lib/permissionCapabilities";
import { answerHumanItem, dismissHumanItem } from "../../state/humanItems";
import { createTeammate } from "../../state/teamAgents";
import { ContextQuestions } from "./RunSideNeeds";
import { RunSideView } from "./RunSidePanel";
import { TeamPanelView } from "./TeamPanel";
import workStyles from "./WorkSide.module.css";

/** Team management panel connected to hub mutations and caches. */
export function TeamPanel({
  work,
  roundId,
  worker,
  agents,
  onChanged,
  spend,
}: {
  work: Work;
  roundId?: string;
  worker?: string;
  agents?: Agent[];
  onChanged?: () => void;
  spend?: number | null;
}) {
  const plugins = usePlugins();
  const hubInfo = useHubInfo();
  const settings = useOperation("work.team_permission");
  return (
    <TeamPanelView
      workId={work.id}
      teamPermission={work.team_permission}
      hostOs={hubInfo.data?.machine?.os}
      permissionAccess={permissionEditAccess(settings)}
      roundId={roundId}
      team={work.team}
      worker={worker}
      repo={work.repo}
      lead={work.lead}
      agents={agents}
      plugins={plugins.data}
      resetKey={work.id}
      onChanged={onChanged}
      spend={spend}
      formatError={errorText}
      onSetModel={async (agentId, model, effort, speed) => {
        const updated = await api.setModel(agentId, model, effort, speed);
        upsertAgentInCache(updated);
        return updated;
      }}
      onCreateTeammate={async (member, memberRepo) => {
        const made = await createTeammate(member, memberRepo);
        upsertAgentInCache(made);
        return made;
      }}
      onSetWorkTeam={async (id, members, nextWorker) => {
        const updated = await api.setWorkTeam(id, { members, worker: nextWorker });
        patchWorkInCache(updated);
        return updated;
      }}
      onSetWorkTeamPermission={async (id, choice) => {
        const updated = await api.setWorkTeamPermission(id, choice);
        patchWorkInCache(updated);
        return updated;
      }}
    />
  );
}

async function resetContinuation(runId: string) {
  try {
    await api.updateRunPolicy(runId, resetBody());
  } catch (err) {
    throw new Error(failureText(err instanceof ApiError ? err.status : 0, errorText(err)));
  }
}

async function savePolicy(runId: string, body: { plan_approval?: PlanApproval; land?: LandPolicy }) {
  try {
    const res = await api.updateRunPolicy(runId, { reset_attempts: false, ...body });
    return res.run.config.policy;
  } catch (err) {
    throw new Error(failureText(err instanceof ApiError ? err.status : 0, errorText(err)));
  }
}

export function TeamQuestions({ items, agents, questionId, error }: { items: HumanItem[]; agents?: Agent[]; questionId?: string; error?: string }) {
  if (!items.length && !error) return null;
  return (
    <section className={`${workStyles.workNeeds} ${workStyles.workNeedsSide}`} aria-label="等你">
      <h3>等你</h3>
      <div className={workStyles.workNeedsBody}>
        <ContextQuestions items={items} agents={agents} questionId={questionId} error={error} onAnswer={answerHumanItem} onDismiss={dismissHumanItem} />
      </div>
    </section>
  );
}

/** RunSide connected to hub run policy and team actions. */
export function RunSide({
  work,
  run,
  tasks,
  tasksLoading,
  activity,
  taskActivity,
  agents,
  asks,
  picker,
  ending,
  selectedTask,
  detail,
  agentId,
  questionId,
  questionError,
  onPlanDone,
}: {
  work: Work;
  run: Run;
  tasks: Task[];
  tasksLoading: boolean;
  activity?: ExecutionActivity;
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  ending?: ReactNode;
  selectedTask?: string;
  detail: { data?: RunDetail; error?: string };
  agentId?: string;
  questionId?: string;
  questionError?: string;
  onPlanDone: () => void;
}) {
  return (
    <RunSideView
      run={run}
      tasks={tasks}
      tasksLoading={tasksLoading}
      activity={activity}
      taskActivity={taskActivity}
      agents={agents}
      asks={asks}
      picker={picker}
      ending={ending}
      selectedTask={selectedTask}
      detail={detail}
      agentId={agentId}
      questionId={questionId}
      questionError={questionError}
      onPlanDone={onPlanDone}
      teamPanel={
        <TeamPanel
          work={work}
          roundId={run.id}
          worker={run.config.worker}
          agents={agents}
        />
      }
      onContinue={() => resetContinuation(run.id)}
      onSavePolicy={(body) => savePolicy(run.id, body)}
      onAnswer={answerHumanItem}
      onDismiss={dismissHumanItem}
    />
  );
}
