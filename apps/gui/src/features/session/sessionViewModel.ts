import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Transcript } from "@bindings/Transcript";
import { planWaitsForPerson } from "../../lib/policy.ts";
import { segmentsOf } from "../../lib/segments.ts";
import { latestErrorOf, pendingReceipts, turnsOf } from "../../lib/transcriptFold.ts";
import type { LiveTurn } from "./liveTurnModel";
import { activityWord, taskWord } from "../../lib/taskWord.ts";
import { isRunActive } from "../../lib/taskState.ts";
import { moderationTurn, selectWorkingTask } from "./model.ts";
import { relationKind } from "../../lib/relations.ts";
import { runHash } from "../../lib/routes.ts";
import type { Execution } from "./types.ts";

/** Computes derived view state for SessionPage from raw transcript, runs, and agents. */
export function deriveSessionViewState({
  transcript,
  runs,
  led,
  everyone,
}: {
  transcript: Transcript;
  runs: RunDetail[];
  led: RunDetail[];
  everyone: Agent[];
}) {
  const { agent } = transcript;
  const turns = turnsOf(transcript);
  const latestErr = latestErrorOf(transcript);
  const teamIds = transcript.team ?? [];
  const pendingPlans = runs.filter(
    (d) => d.run.planner === agent.id && d.run.status === "awaiting_approval" && planWaitsForPerson(d.run),
  );
  const associated = [...new Map([...runs, ...led.filter(d => !runs.some(row => row.run.id === d.run.id))].map((d) => [d.run.id, d])).values()];
  const tasks = associated.flatMap((d) =>
    d.tasks.filter((t) => t.assignee === agent.id || t.reviewer === agent.id).map((t) => ({ run: d.run, task: t })),
  );
  const segments = segmentsOf(agent.id, associated).map((segment) => {
    const detail = associated.find((entry) => entry.run.id === segment.run_id);
    const task = detail?.tasks.find((task) => task.id === segment.id);
    return task && detail ? { ...segment, word: taskWord(task, detail.tasks, detail.task_activity?.[task.id], detail.task_verification?.[task.id]) } : segment;
  });
  const queued = pendingReceipts(transcript);
  const poisoned = moderationTurn(turns, agent.status, latestErr?.message);
  const recruits = teamIds.flatMap((id) => everyone.filter((a) => a.id === id && !a.archived_at));
  const runningTurn = turns.findLast((turn) => !turn.completed_at);
  const workingTask = selectWorkingTask(tasks);
  const live: LiveTurn | undefined = runningTurn
    ? {
        agentId: agent.id,
        since: Date.parse(runningTurn.started_at!),
        ...(runningTurn.last_output_at ? { lastOutputAt: Date.parse(runningTurn.last_output_at) } : {}),
        items: runningTurn.items,
        ...(workingTask
          ? {
              task: workingTask.task,
              run: workingTask.run,
              siblings: associated.find((d) => d.run.id === workingTask.run.id)?.tasks,
              taskActivity: associated.find((d) => d.run.id === workingTask.run.id)?.task_activity,
              taskVerification: associated.find((d) => d.run.id === workingTask.run.id)?.task_verification?.[workingTask.task.id],
            }
          : {}),
      }
    : undefined;
  const activeLedRun =
    runs.find((d) => d.run.planner === agent.id && isRunActive(d.run.status))?.run ??
    led.find((d) => isRunActive(d.run.status))?.run;
  const mates = recruits;

  return {
    turns,
    latestErr,
    teamIds,
    pendingPlans,
    tasks,
    segments,
    queued,
    poisoned,
    live,
    activeLedRun,
    mates,
  };
}

/** The task identity and state shown in a session header while assigned to a round. */
export function headerTask(agent: Agent, x: Execution, runs: RunDetail[]) {
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const taskDetail = x ? runs.find((d) => d.run.id === x.run_id) : undefined;
  const taskRun = taskDetail?.run;
  const assignedTask = taskDetail?.tasks.find((t) => t.id === x?.task_id);
  return x && !leading && x.task_id && x.task_key
    ? {
        id: x.task_id,
        key: x.task_key,
        href: taskRun ? runHash(taskRun, x.task_id) : undefined,
        word: assignedTask && taskDetail ? taskWord(assignedTask, taskDetail.tasks, taskDetail.task_activity?.[assignedTask.id], taskDetail.task_verification?.[assignedTask.id]) : activityWord(undefined),
      }
    : undefined;
}
