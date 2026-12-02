import type { Event as HubEvent } from "@bindings/Event";
import { api } from "../../api";
import { useHubData } from "../../hub";
function concerns(runId: string, e: HubEvent): boolean {
  switch (e.type) {
    case "run.continuation_changed":
    case "run.status_changed":
    case "run.plan_submitted":
      return e.data.id === runId;
    case "task.status_changed":
    case "task.checked":
    case "task.rerouted":
    case "task.handed_off":
    // A retry says so in the task's progress and adds a run to it (multica §2.5).
    case "task.progress":
      return e.data.run_id === runId;
    default:
      return false;
  }
}

export function useRun(runId: string) {
  return useHubData(() => api.getRun(runId), [runId], (e) => concerns(runId, e));
}
