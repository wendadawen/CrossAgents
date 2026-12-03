import { useMemo } from "react";
import type { WorkRound } from "@bindings/WorkRound";
import { api, errorText } from "../api";
import { WORK_RENAMED_TOAST } from "../lib/WorkTitleEditor";
import { useAgents } from "../state/agents";
import { useHubData } from "../state/hub";
import { waitingInRun } from "../state/notices";
import { isRunTreeEvent } from "../state/runTree";
import { useQuestions } from "../state/humanItems";

export function useWorkPageData({ workId, roundId }: { workId: string; roundId?: string }) {
  const detail = useHubData(
    () => api.getWork(workId),
    [workId],
    (e) => isRunTreeEvent(e) || e.type.startsWith("work."),
  );
  const agents = useAgents();
  const questions = useQuestions();

  const { places, rounds } = useMemo(() => {
    const places: WorkRound[] = detail.data?.rounds ?? [];
    const runs = new Map((detail.data?.runs ?? []).map((run) => [run.id, run]));
    const rounds = places.flatMap((place) => {
      const run = runs.get(place.run_id);
      return run ? [run] : [];
    });
    return { places, rounds };
  }, [detail.data]);
  const selected = rounds.find((r) => r.id === roundId) ?? rounds[rounds.length - 1];
  const selectedId = selected?.id;
  const runDetail = useHubData(
    () => selectedId ? api.getRun(selectedId) : Promise.resolve(undefined),
    [selectedId],
    isRunTreeEvent,
  );

  const currentDetail = runDetail.data?.run.id === selectedId ? runDetail.data : undefined;
  const currentRun = currentDetail?.run ?? selected;
  const tasks = currentDetail?.tasks ?? [];
  const activity = currentDetail?.activity ?? places.find((place) => place.run_id === selectedId)?.activity;
  const taskActivity = currentDetail?.task_activity;
  // Only what needs a hand counts as 等你; a notice (a run_finish summary) does not.
  const asks = currentRun ? waitingInRun(questions.data?.items ?? [], currentRun) : [];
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

  const reloadAll = () => {
    detail.reload();
    runDetail.reload();
  };

  const renameWork = (id: string, next: string, onToast: (msg: string) => void) => {
    api.renameWork(id, next).then(
      () => {
        detail.reload();
        onToast(WORK_RENAMED_TOAST);
      },
      (err) => onToast(errorText(err)),
    );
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
    asks,
    allEnded,
    places,
    deleted,
    roundNo,
    reloadAll,
    renameWork,
  };
}
