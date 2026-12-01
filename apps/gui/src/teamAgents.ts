// Making and reading the agents a team is made of: the home page makes them before it starts a
// work group, the work group's side makes one when a teammate changes vendor or is added.

import type { Agent } from "@bindings/Agent";
import type { AgentProfile } from "@bindings/AgentProfile";
import { api } from "./api";
import { accountOf, effortOf, speedOf } from "./lib/models";
import { configWithPermission, permissionOf, type PermissionChoice } from "./lib/permission";
import type { Choice, Member } from "./lib/team";

/** The config a new agent on `choice` starts with: its account, reasoning effort and speed tier. */
export const configFor = (choice: Choice, effort?: string, speed?: string) => ({
  ...(choice.account ? { account: choice.account } : {}),
  ...(effort ? { effort } : {}),
  ...(speed ? { speed } : {}),
});

/** A new agent (the hub names it: a person's name, never the model's) working in `dir`. */
export function createAgentOn(role: "planner" | "worker", choice: Choice, dir: string, effort?: string, permission?: PermissionChoice, speed?: string): Promise<Agent> {
  return api.createAgent({
    plugin: choice.plugin,
    driver: null,
    model: choice.model,
    role,
    cwd: dir,
    config: permission === undefined ? configFor(choice, effort, speed) : configWithPermission(configFor(choice, effort, speed), permission),
    profile: { avatar: null, color: null } as AgentProfile,
  });
}

/** An existing teammate as a row edits it. */
export function memberOf(agent: Agent): Member {
  const account = accountOf(agent);
  return { plugin: agent.plugin, model: agent.model ?? "", ...(account ? { account } : {}), effort: effortOf(agent.config) ?? "", speed: speedOf(agent.config) ?? "" };
}

/** A new teammate like `member`, in `dir`; `like` hands over its permission. */
export function createTeammate(member: Member, dir: string, like?: Agent): Promise<Agent> {
  return createAgentOn("worker", member, dir, member.effort || undefined, like ? permissionOf(like) : undefined, member.speed || undefined);
}
