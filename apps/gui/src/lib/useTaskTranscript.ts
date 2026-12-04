import { api } from "../api";
import { useHubData } from "../state/hub";

/** Transcript of a worker agent, kept fresh on turn diffs and turn completion. */
export function useTaskTranscript(workerId?: string) {
  return useHubData(
    () => (workerId ? api.transcript(workerId) : Promise.resolve(undefined)),
    [workerId],
    (e) => !!workerId && (e.type === "agent.turn_diff" || e.type === "agent.turn_completed") && e.data.id === workerId,
  );
}
