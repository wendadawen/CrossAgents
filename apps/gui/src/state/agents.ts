import type { Agent } from "@bindings/Agent";
import { api } from "../api";
import { useSharedAgents, useWorks } from "./hub";
import { agentModel } from "../lib/brands";
import type { PermissionChoice } from "../lib/permission";
import { displayName } from "../lib/text";
import { goesByName, workGroupMembers } from "../lib/workGroup";
import { useRunTree } from "./runTree";

/** `config.setting_sources`, kept as it is when only the permission changes. */
export function settingSourcesOf(agent: Pick<Agent, "config">): string | null {
  const value = (agent.config as Record<string, unknown> | null | undefined)?.setting_sources;
  return typeof value === "string" ? value : null;
}

/**
 * Stores the choice through `POST …/settings` — the same request the Agents editor sends:
 * the agent's own setting_sources (or null) rides along, so nothing else changes.
 */
export async function applyPermission(agent: Pick<Agent, "id" | "config">, choice: PermissionChoice): Promise<Agent> {
  return api.agentSettings(agent.id, { setting_sources: settingSourcesOf(agent), permission: choice });
}

/** All agents, kept fresh by agent events; for showing names instead of ids. */
export function useAgents() {
  return useSharedAgents();
}

let groupCache: { works: unknown; runs: unknown; members: Set<string> } | undefined;

/** Everyone in a work group (lib/workGroup.ts), from the shared works and recent rounds. */
export function useWorkGroupMembers(): Set<string> {
  const works = useWorks().data;
  const runs = useRunTree().data;
  if (!groupCache || groupCache.works !== works || groupCache.runs !== runs) {
    groupCache = { works, runs, members: workGroupMembers(works ?? [], runs ?? []) };
  }
  return groupCache.members;
}

/**
 * What a reply or a status line calls the agent: its name in a work group; in a one-person
 * conversation, which shows no name, the model it runs on.
 */
export function useSpeakerName(agent: Agent): string {
  const named = goesByName(agent, useWorkGroupMembers());
  return named ? displayName(agent) : agentModel(agent);
}
