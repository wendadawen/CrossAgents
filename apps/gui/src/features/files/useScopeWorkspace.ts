import { api } from "../../api";
import { wsName } from "../../lib/projectView";
import { useAgents } from "../../state/agents";
import { useSharedHubResource } from "../../state/hubCacheStore";
import { isRunTreeEvent } from "../../state/runTree";
import { scopeWorkspacePath, type FileScope } from "./model";

/** A file scope's project name comes from Hub identity, independently of its resolved file root. */
export function useScopeWorkspaceName(scope: FileScope): string | undefined {
  const agents = useAgents();
  const agent = scope.kind === "agent" ? agents.data?.find((item) => item.id === scope.agent) : undefined;
  const runId = scope.kind === "agent" ? undefined : scope.run;
  const detail = useSharedHubResource(runId ? `runDetail:${runId}` : null, () => api.getRun(runId!), isRunTreeEvent);
  const workspacePath = scopeWorkspacePath(scope, agent, detail.data?.run);
  return workspacePath ? wsName(workspacePath) : undefined;
}
