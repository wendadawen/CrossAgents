import type { LandMode } from "@bindings/LandMode";
import { api } from "../api";
import { useHubData } from "../state/hub";

export function useRunDiff(runId: string, enabled: boolean) {
  return useHubData(
    () => (enabled ? api.runDiff(runId) : Promise.resolve(undefined)),
    [runId, enabled],
    () => false,
  );
}

export function useRunChangesDiff(runId: string) {
  return useHubData(
    () => api.runDiff(runId),
    [runId],
    (e) => e.type === "task.status_changed" && e.data.run_id === runId,
  );
}

export const landRun = (runId: string, mode: LandMode) => api.landRun(runId, mode);
export const finishRun = (runId: string) => api.finishRun(runId);
