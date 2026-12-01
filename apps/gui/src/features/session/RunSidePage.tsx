import { useEffect, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ApiError, api, errorText } from "../../api";
import { patchWorkInCache, upsertAgentInCache } from "../../hub";
import { failureText, resetBody } from "../../lib/continuation";
import { useNodePlugins } from "../../nodes";
import { openTool } from "../../panes";
import { applyPermission } from "../../permissionPicks";
import { isRunActive, stopProjectRun, useStoppingRun } from "../../runTree";
import { createAgentOn, createTeammate } from "../../teamAgents";
import { RunNeedsView, RunSideView, StopRunButtonView } from "./RunSidePanel";
import { TeamPanelView } from "./TeamPanel";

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
  const active = isRunActive(run.status);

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
    <StopRunButtonView
      active={active}
      stopping={stopping}
      compact={compact}
      error={error}
      onStop={() => void stop()}
    />
  );
}

/** Team management panel connected to hub mutations and caches. */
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
  team: string[];
  worker?: string;
  repo: string;
  lead?: string;
  agents?: Agent[];
  resetKey: string;
  onChanged?: () => void;
  spend?: number | null;
}) {
  const plugins = useNodePlugins();
  return (
    <TeamPanelView
      workId={workId}
      team={team}
      worker={worker}
      repo={repo}
      lead={lead}
      agents={agents}
      plugins={plugins.data}
      resetKey={resetKey}
      onChanged={onChanged}
      spend={spend}
      formatError={errorText}
      onSetModel={async (agentId, model, effort, speed) => {
        const updated = await api.setModel(agentId, model, effort, speed);
        upsertAgentInCache(updated);
        return updated;
      }}
      onCreateTeammate={async (member, memberRepo, likeAgent, picked) => {
        const made =
          picked === undefined
            ? await createTeammate(member, memberRepo, likeAgent)
            : await createAgentOn("worker", member, memberRepo, member.effort || undefined, picked, member.speed || undefined);
        upsertAgentInCache(made);
        return made;
      }}
      onSetWorkTeam={async (id, members, nextWorker) => {
        const updated = await api.setWorkTeam(id, { members, worker: nextWorker });
        patchWorkInCache(updated);
        return updated;
      }}
      onApplyPermission={(agent, choice) => applyPermission(agent, choice)}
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

export function RunNeeds({
  run,
  asks,
  agents,
  place,
}: {
  run: Run;
  asks: HumanItem[];
  agents?: Agent[];
  place: "side" | "top";
}) {
  return (
    <RunNeedsView
      run={run}
      asks={asks}
      agents={agents}
      place={place}
      onContinue={() => resetContinuation(run.id)}
    />
  );
}

/** RunSide connected to hub run policy and team actions. */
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
  const [cancelError, setCancelError] = useState<string>();
  useEffect(() => setCancelError(undefined), [run.id, run.status]);
  return (
    <RunSideView
      run={run}
      tasks={tasks}
      agents={agents}
      asks={asks}
      picker={picker}
      selectedTask={selectedTask}
      cancelError={cancelError}
      stopButton={<StopRunButton run={run} compact onError={setCancelError} />}
      teamPanel={
        <TeamPanel
          workId={run.work_id}
          team={run.config.team}
          worker={run.config.worker}
          repo={run.repo}
          lead={run.planner}
          agents={agents}
          resetKey={run.id}
        />
      }
      onContinue={() => resetContinuation(run.id)}
      onSavePolicy={(body) => savePolicy(run.id, body)}
      onOpenChanges={() => openTool("graph", { run: run.id })}
      onOpenFiles={() => openTool("files", { run: run.id })}
    />
  );
}
