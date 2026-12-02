import { useMemo } from "react";
import { api, errorText } from "../api";
import { WORK_RENAMED_TOAST } from "../lib/WorkTitleEditor";
import { useAgents } from "../state/agents";
import { useHubData } from "../state/hub";
import { waitingInRun } from "../state/notices";
import { useRun } from "../lib/useRun";
import { useQuestions } from "../state/humanItems";

export function useWorkPageData({ workId, roundId }: { workId: string; roundId?: string }) {
  const detail = useHubData(
    () => api.getWork(workId),
    [workId],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const agents = useAgents();
  const questions = useQuestions();

  const rounds = useMemo(() => (detail.data?.runs ?? []).slice().sort((a, b) => a.created_at.localeCompare(b.created_at)), [detail.data]);
  const selected = rounds.find((r) => r.id === roundId) ?? rounds[rounds.length - 1];
  const runDetail = useRun(selected?.id ?? "");

  const currentRun = runDetail.data?.run ?? selected;
  const tasks = runDetail.data?.tasks ?? [];
  // Only what needs a hand counts as 等你; a notice (a run_finish summary) does not.
  const asks = currentRun ? waitingInRun(questions.data?.items ?? [], currentRun) : [];
  const allEnded = tasks.length > 0 && tasks.every((t) => ["merged", "failed", "cancelled"].includes(t.status));
  const deleted = (detail.data?.history ?? [])
    .filter((h) => h.deleted)
    .map((h) => ({ id: h.run_id, title: h.title, at: h.ended_at ?? h.created_at }))
    .sort((a, b) => b.at.localeCompare(a.at));
  const roundNo = currentRun ? rounds.findIndex((r) => r.id === currentRun.id) + 1 : 0;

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
    tasks,
    asks,
    allEnded,
    deleted,
    roundNo,
    reloadAll,
    renameWork,
  };
}
