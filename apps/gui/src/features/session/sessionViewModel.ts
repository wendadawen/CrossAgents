import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Transcript } from "@bindings/Transcript";
import { inNextUp } from "../../lib/conversation.ts";
import { planWaitsForPerson } from "../../lib/policy.ts";
import { segmentsOf } from "../../lib/segments.ts";
import { latestErrorOf, turnsOf } from "../../lib/transcriptFold.ts";
import type { LiveTurn } from "./liveTurnModel";
import { taskWord } from "../../lib/taskWord.ts";
import { isRunActive } from "../../lib/taskState.ts";
import { homeOf, isChat, wsKey } from "../../lib/projectView.ts";
import { moderationTurn, selectWorkingTask } from "./model.ts";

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
    (d) => (d.run.planner === agent.id || d.run.origin_chat_id === agent.id) && d.run.status === "awaiting_approval" && planWaitsForPerson(d.run),
  );
  const associated = [...new Map([...runs, ...led].map((d) => [d.run.id, d])).values()];
  const tasks = associated.flatMap((d) =>
    d.tasks.filter((t) => t.assignee === agent.id || t.reviewer === agent.id).map((t) => ({ run: d.run, task: t })),
  );
  const segments = segmentsOf(agent.id, associated).map((segment) => {
    const detail = associated.find((entry) => entry.run.id === segment.run_id);
    const task = detail?.tasks.find((task) => task.id === segment.id);
    return task && detail ? { ...segment, word: taskWord(task, detail.tasks, detail.task_activity?.[task.id]) } : segment;
  });
  const queued = turns.filter(inNextUp);
  const poisoned = moderationTurn(turns, agent.status, latestErr?.message);
  const recruits = teamIds.flatMap((id) => everyone.filter((a) => a.id === id && !a.archived_at));
  const runningTurn = turns.findLast((turn) => !!turn.started_at && !turn.completed_at);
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
            }
          : {}),
      }
    : undefined;
  const activeLedRun =
    runs.find((d) => d.run.planner === agent.id && isRunActive(d.run.status))?.run ??
    led.find((d) => isRunActive(d.run.status))?.run;
  const mates = [
    ...recruits,
    ...(isChat(agent)
      ? []
      : everyone.filter(
          (a) => a.id !== agent.id && !a.archived_at && !recruits.includes(a) && wsKey(homeOf(a)) === wsKey(homeOf(agent)),
        )),
  ];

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
