import { useEffect, useState } from "react";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import type { TurnDiffResponse } from "@bindings/TurnDiffResponse";
import type { CommitGraph as Graph } from "@bindings/CommitGraph";
import type { Event as HubEvent } from "@bindings/Event";
import { api, errorText } from "../../api";
import { useHubData } from "../../state/hub";
import { useSession } from "../../state/session";
import { activeTurnDiffState, turnDiffKey } from "../../lib/diff";
import { turnsOf } from "../../lib/transcriptFold";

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

/** The transcript's real turn entries for the conversation selected in the tool dock. */
export function useGraphTurns(agent: string) {
  const { transcript, error } = useSession(agent);
  return { turns: turnsOf(transcript), loading: !transcript, error };
}

/** Reload live diffs as their stat changes and ignore out-of-date results. */
export function useTurnDiff(agent: string, turn: TranscriptTurn) {
  const [state, setState] = useState<{ key: string; data?: TurnDiffResponse; error?: string }>();
  const key = turnDiffKey(turn.message_id, turn.diff!);
  useEffect(() => {
    let live = true;
    api.turnDiff(agent, turn.message_id).then(
      (data) => live && setState({ key, data }),
      (err) => live && setState({ key, error: errorText(err) }),
    );
    return () => { live = false; };
  }, [agent, key]);
  return activeTurnDiffState(state, key);
}
