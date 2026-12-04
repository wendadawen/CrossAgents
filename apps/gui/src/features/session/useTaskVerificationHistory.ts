import type { RunTrace } from "@bindings/RunTrace";
import { request } from "../../lib/apiClient";
import { useSharedHubResource } from "../../state/hubCacheStore";

/** Fetch the durable run trace on disclosure and share it across task histories of the run. */
export function useTaskVerificationHistory(runId: string, taskId: string, open: boolean) {
  const trace = useSharedHubResource<RunTrace>(
    open ? `runTrace:${runId}` : null,
    () => request<RunTrace>("GET", `/v1/runs/${encodeURIComponent(runId)}/trace`),
    (event) => event.type === "agent.turn_completed" || event.type === "agent.mcp_request" ||
      event.type === "agent.mcp_execution" || event.type === "agent.mcp_caller_disconnected" ||
      ((event.type === "task.command" || event.type === "task.checked") && event.data.run_id === runId),
  );
  return {
    history: trace.data?.tasks.find((task) => task.task_id === taskId),
    leadRequests: trace.data?.lead.mcp_requests,
    loading: trace.loading,
    error: trace.error,
    hasTrace: !!trace.data,
  };
}
