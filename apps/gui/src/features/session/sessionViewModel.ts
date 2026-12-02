import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Transcript } from "@bindings/Transcript";
import { inNextUp } from "../../lib/conversation.ts";
import { planWaitsForPerson } from "../../lib/policy.ts";
import { segmentsOf } from "../../lib/segments.ts";
import { latestErrorOf, turnsOf } from "../../lib/transcriptFold.ts";
import type { LiveTurn } from "../../liveTurn.tsx";
import { ACTIVE_RUN, isRunActive } from "../../runTree.ts";
import { homeOf, isChat, wsKey } from "../../workspace.ts";
import { moderationTurn, selectWorkingTask } from "./model.ts";
import type { HeaderExtras } from "./types.ts";

/** Computes derived view state for SessionPage from raw transcript, runs, and agents. */
export function deriveSessionViewState({
  transcript,
  runs,
  led,
  everyone,
  head,
}: {
  transcript: Transcript;
  runs: RunDetail[];
  led: RunDetail[];
  everyone: Agent[];
  head?: HeaderExtras;
}) {
  const { agent } = transcript;
  const turns = turnsOf(transcript);
  const latestErr = latestErrorOf(transcript);
  const teamIds = transcript.team ?? [];
  const pendingPlans = runs.filter(
    (d) => (d.run.planner === agent.id || d.run.origin_chat_id === agent.id) && d.run.status === "awaiting_approval" && planWaitsForPerson(d.run),
  );
  const liveRuns = runs.filter(
    (d) => d.run.planner === agent.id && ACTIVE_RUN.includes(d.run.status) && d.run.status !== "awaiting_approval",
  );
  const associated = [...new Map([...runs, ...led].map((d) => [d.run.id, d])).values()];
  const tasks = associated.flatMap((d) =>
    d.tasks.filter((t) => t.assignee === agent.id || t.reviewer === agent.id).map((t) => ({ run: d.run, task: t })),
  );
  const segments = segmentsOf(agent.id, associated);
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
          ? { task: workingTask.task, siblings: runs.find((d) => d.run.id === workingTask.run.id)?.tasks }
          : {}),
      }
    : undefined;
  const activeLedRun = !head
    ? (runs.find((d) => d.run.planner === agent.id && isRunActive(d.run.status))?.run ??
      led.find((d) => isRunActive(d.run.status))?.run)
    : undefined;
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
    liveRuns,
    tasks,
    segments,
    queued,
    poisoned,
    live,
    activeLedRun,
    mates,
  };
}
