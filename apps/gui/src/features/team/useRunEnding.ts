import type { LandMode } from "@bindings/LandMode";
import { api } from "../../api";

export const landRun = (runId: string, mode: LandMode) => api.landRun(runId, mode);
export const finishRun = (runId: string) => api.finishRun(runId);
