import type { WorkDetail } from "@bindings/WorkDetail";
import { api } from "../api";
import { useAgents } from "../state/agents";
import { useQuestions } from "../state/humanItems";
import { useSharedHubResource } from "../state/hubCacheStore";
import { isRunTreeEvent } from "../state/runTree";
import { workRouteContext, selectWorkRound } from "./workGroup";

const workEvent = (event: Parameters<typeof isRunTreeEvent>[0]) => isRunTreeEvent(event) || event.type.startsWith("work.");

/** Both the conversation and dock use the same keyed resources and round selection. */
export function useWorkContext(route: readonly string[]) {
  const agents = useAgents();
  const questions = useQuestions();
  const target = workRouteContext(route, agents.data);
  const { workId, agentId, roundId, segmentId, questionId } = target;
  const detail = useSharedHubResource<WorkDetail>(
    workId ? `workDetail:${workId}` : null,
    () => api.getWork(workId!),
    workEvent,
  );
  const work = detail.data;
  const question = questions.data?.items.find(item => item.id === questionId && item.from === agentId);
  // A historical segment link carries a task id. Resolve against every round of the
  // owning work, even when that round has aged out of the sidebar's recent run cache.
  const segmentRound = useSharedHubResource(
    work && segmentId && !roundId ? `workSegment:${work.work.id}:${segmentId}:${work.runs.map(run => run.id).join(",")}` : null,
    async () => {
      const details = await Promise.all(work!.runs.map(run => api.getRun(run.id)));
      return details.find(row => row.tasks.some(task => task.id === segmentId))?.run.id ?? null;
    },
    workEvent,
  );
  const requestedRound = roundId ?? question?.run_id ?? segmentRound.data ?? undefined;
  const focusError = segmentRound.error ?? (segmentRound.data === null ? "本轮任务不存在或已删除" : undefined);
  const waitingForFocus = Boolean((segmentId && !roundId && !focusError && segmentRound.data === undefined) || (questionId && !roundId && !questions.data && !questions.error));
  const selected = work && !waitingForFocus && !focusError ? selectWorkRound(work, requestedRound) : undefined;
  const runDetail = useSharedHubResource(
    selected ? `runDetail:${selected.id}` : null,
    () => api.getRun(selected!.id),
    isRunTreeEvent,
  );
  return { target, detail, selected, runDetail, agents, questions, waitingForFocus, requestedRound, focusError };
}

export type WorkContext = ReturnType<typeof useWorkContext>;

/** The route context consumed by the team tool pane. */
export type TeamPaneTarget = {
  context: WorkContext;
  selectedTask?: string;
};
