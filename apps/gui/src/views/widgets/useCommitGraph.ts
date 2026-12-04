import type { CommitGraph as Graph } from "@bindings/CommitGraph";
import type { Event as HubEvent } from "@bindings/Event";
import { api } from "../../api";
import { useHubData } from "../../state/hub";

export type GraphScope = { kind: "run"; run: string } | { kind: "agent"; agent: string };

function relevant(scope: GraphScope, e: HubEvent): boolean {
  if (scope.kind === "run") return (e.type === "task.status_changed" && e.data.run_id === scope.run) || (e.type === "run.status_changed" && e.data.id === scope.run);
  return e.type === "agent.turn_completed" && e.data.id === scope.agent;
}

export function useCommitGraph(scope: GraphScope, limit: number) {
  const key = scope.kind === "run" ? scope.run : scope.agent;
  return useHubData<Graph>(
    () => (scope.kind === "run" ? api.runGraph(scope.run, limit) : api.agentGraph(scope.agent, limit)),
    [scope.kind, key, limit],
    (e) => relevant(scope, e),
  );
}

export function useCommitDiff(scope: GraphScope, sha: string) {
  const key = scope.kind === "run" ? scope.run : scope.agent;
  return useHubData(
    () => (scope.kind === "run" ? api.runCommitDiff(scope.run, sha) : api.agentCommitDiff(scope.agent, sha)),
    [scope.kind, key, sha],
    () => false,
  );
}
