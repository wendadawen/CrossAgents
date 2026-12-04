// Making and reading the agents a team is made of: the home page makes them before it starts a
// work group, the work group's side makes one when a teammate changes vendor or is added.

import type { Agent } from "@bindings/Agent";
import { api } from "../api";
import { accountOf, effortOf, speedOf } from "../lib/models";
import type { Choice, Member } from "../lib/team";

/** The config a new agent on `choice` starts with: its account, reasoning effort and speed tier. */
export const configFor = (choice: Choice, effort?: string, speed?: string) => ({
  ...(choice.account ? { account: choice.account } : {}),
  ...(effort ? { effort } : {}),
  ...(speed ? { speed } : {}),
});

/** A new agent (the hub names it: a person's name, never the model's) working in `dir`. */
export function createAgentOn(choice: Choice, dir: string, effort?: string, speed?: string): Promise<Agent> {
  return api.createTeamAgent({
    plugin: choice.plugin,
    driver: null,
    model: choice.model,
    cwd: dir,
    config: configFor(choice, effort, speed),
  });
}

/** An existing teammate as a row edits it. */
export function memberOf(agent: Agent): Member {
  const account = accountOf(agent);
  return { plugin: agent.plugin, model: agent.model ?? "", ...(account ? { account } : {}), effort: effortOf(agent.config) ?? "", speed: speedOf(agent.config) ?? "" };
}

/** A new teammate in `dir`; the work group supplies its permission when it joins. */
export function createTeammate(member: Member, dir: string): Promise<Agent> {
  return createAgentOn(member, dir, member.effort || undefined, member.speed || undefined);
}
