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

export const landRun = (runId: string, mode: LandMode) => api.landRun(runId, mode);
export const finishRun = (runId: string) => api.finishRun(runId);
