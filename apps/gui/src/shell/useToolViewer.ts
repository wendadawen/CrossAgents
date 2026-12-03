import { useAgents } from "../state/agents";

/** Reads the agents list for the tool-column viewer filter without importing data stores in shell components. */
export function useToolViewer(follow?: string): string | null {
  const agents = useAgents();
  return agents.data?.find((a) => follow && a.id === follow)?.id ?? null;
}
