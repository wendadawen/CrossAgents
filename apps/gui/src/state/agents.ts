import { useMemo } from "react";
import type { Agent } from "@bindings/Agent";
import { useSharedAgents } from "./hub";
import { agentModel } from "../lib/brands";
import { displayName } from "../lib/text";
import { goesByName } from "../lib/workGroup";

/** All agents, kept fresh by agent events; for showing names instead of ids. */
export function useAgents() {
  return useSharedAgents();
}

/** Persisted product identity supplied by the Hub. */
export function useWorkGroupMembers(): Set<string> {
  const agents = useAgents().data;
  return useMemo(() => new Set((agents ?? []).filter((agent) => agent.session_domain === "team").map((agent) => agent.id)), [agents]);
}

/**
 * What a reply or a status line calls the agent: its name in a work group; in a one-person
 * conversation, which shows no name, the model it runs on.
 */
export function useSpeakerName(agent: Agent): string {
  const named = goesByName(agent, useWorkGroupMembers());
  return named ? displayName(agent) : agentModel(agent);
}
