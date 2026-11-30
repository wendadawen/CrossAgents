import { api } from "./api";
import { useSharedHubResource } from "./hub";

/** Runs shown in the sidebar, newest first. */
const SIDEBAR_RUNS = 12;

/** Recent runs with their tasks, for grouping sessions by run and for what waits for the person. */
export function useRunTree() {
  return useSharedHubResource(
    "runTree",
    async () => {
      const { runs } = await api.listRuns();
      const recent = runs.slice().sort((a, b) => b.created_at.localeCompare(a.created_at)).slice(0, SIDEBAR_RUNS);
      return Promise.all(recent.map((r) => api.getRun(r.id)));
    },
    (e) => e.type.startsWith("run.") || e.type === "task.status_changed" || e.type === "task.handed_off",
    { pinned: true },
  );
}
