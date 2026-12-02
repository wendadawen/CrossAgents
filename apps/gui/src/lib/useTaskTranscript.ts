import { api } from "../api";
import { useHubData } from "../state/hub";
import { openTool } from "../state/panes";

/** Transcript of a worker agent, kept fresh on turn diffs and turn completion. */
export function useTaskTranscript(workerId?: string) {
  return useHubData(
    () => (workerId ? api.transcript(workerId) : Promise.resolve(undefined)),
    [workerId],
    (e) => !!workerId && (e.type === "agent.turn_diff" || e.type === "agent.turn_completed") && e.data.id === workerId,
  );
}

/** Opens the changes tool pane focused on one turn of a worker agent. */
export function openTaskTurn(agent: string, turn: string): void {
  openTool("changes", { agent, turn });
}
