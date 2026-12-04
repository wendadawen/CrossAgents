import { useMemo } from "react";
import type { WorkRound } from "@bindings/WorkRound";
import { api } from "../api";
import { planWaitsForPerson } from "../lib/policy";
import { lookupQuestion, pending } from "../lib/questionRoute";
import type { WorkContext } from "../lib/useWorkContext";
import { WORK_RENAMED_TOAST } from "../lib/workTitle";
export type { WorkContext } from "../lib/useWorkContext";

/** Team pane follows the same resolved route and keyed Hub resources as the conversation. */
export type TeamPaneTarget = {
  context: WorkContext;
  selectedTask?: string;
};

export function useWorkPageData(context: WorkContext, questionId?: string) {
  const { detail, agents, selected, runDetail } = context;

  const { places, rounds } = useMemo(() => {
    const places: WorkRound[] = detail.data?.rounds ?? [];
    const runs = new Map((detail.data?.runs ?? []).map((run) => [run.id, run]));
    const rounds = places.flatMap((place) => {
      const run = runs.get(place.run_id);
      return run ? [run] : [];
    });
    return { places, rounds };
  }, [detail.data]);
  const selectedId = selected?.id;

  const currentDetail = runDetail.data?.run.id === selectedId ? runDetail.data : undefined;
  const currentRun = currentDetail?.run ?? selected;
  const tasks = currentDetail?.tasks ?? [];
  const activity = currentDetail?.activity ?? places.find((place) => place.run_id === selectedId)?.activity;
  const taskActivity = currentDetail?.task_activity;
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  const history = detail.data?.history ?? [];
  const deleted = places
    .filter((place) => place.deleted)
    .map((place) => {
      const row = history.find((item) => item.run_id === place.run_id);
      return { id: place.run_id, title: row?.title ?? "", at: row?.ended_at ?? row?.created_at ?? "", n: place.round };
    })
    .reverse();
  const roundNo = currentRun ? places.find((place) => place.run_id === currentRun.id)?.round ?? 0 : 0;

  // The sidebar and the narrow header indicator use the same pending items for the selected round.
  const questionLookup = lookupQuestion({
    id: questionId,
    items: context.questions.data?.items.filter((item) => item.from === context.target.agentId),
    loading: context.questions.loading,
    error: context.questions.error,
  });
  const questionError = questionLookup === "failed" ? context.questions.error : questionLookup === "missing" ? "找不到这条待办" : undefined;
  const work = detail.data?.work;
  const conversation = context.target.agentId ?? work?.lead;
  const teamIds = new Set(work ? [work.lead, ...work.team] : []);
  const asks = work ? pending(context.questions.data?.items ?? []).filter((item) =>
    (item.id === questionId && item.from === conversation) ||
    (item.run_id ? item.run_id === currentRun?.id : item.from === currentRun?.planner || (!context.requestedRound && teamIds.has(item.from))),
  ) : [];
  const waitingForPerson = asks.some((item) => item.status === "open" && item.kind !== "notice") ||
    (currentRun?.status === "awaiting_approval" && planWaitsForPerson(currentRun));

  const reloadAll = () => {
    detail.reload();
    runDetail.reload();
  };

  const renameWork = async (id: string, next: string, onToast: (msg: string) => void): Promise<void> => {
    await api.renameWork(id, next);
    detail.reload();
    onToast(WORK_RENAMED_TOAST);
  };

  return {
    detail,
    agents,
    rounds,
    selected,
    runDetail,
    currentRun,
    activity,
    taskActivity,
    tasks,
    allEnded,
    places,
    deleted,
    roundNo,
    reloadAll,
    renameWork,
    asks,
    questionLookup,
    questionError,
    waitingForPerson,
  };
}
