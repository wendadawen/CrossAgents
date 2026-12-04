import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";

export const CHATS = "__chats";

export const homeOf = (agent: Pick<Agent, "home">) => agent.home;
export const wsKey = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
export const wsName = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").split("/").pop() || path;

type WorkspaceAgent = Pick<Agent, "id" | "name" | "home">;

export function isChat(agent: WorkspaceAgent): boolean {
  const parts = homeOf(agent).replace(/\\/g, "/").replace(/\/+$/, "").split("/");
  const [home, chats, last] = parts.slice(-3);
  return chats === "chats" && (home === ".crossagents" || last === agent.id || last.toLowerCase() === agent.name.toLowerCase());
}

/** The user's project, independent of the session's current execution directory. */
export function projectPathOf(agent: WorkspaceAgent): string | undefined {
  return isChat(agent) ? undefined : homeOf(agent) || undefined;
}

export type ProjectMember = { agent: Agent; project: string; summary: string | null; status: Agent["status"] };
/** Projects keyed by normalized path. Pins are agent IDs; no activity affects order. */
export function projectMembers(agents: Agent[], runs: RunDetail[], pinned: ReadonlySet<string> = new Set()): Map<string, ProjectMember[]> {
  const groups = new Map<string, Map<string, ProjectMember>>();
  const tasks = runs.flatMap((d) => d.tasks.map((task) => ({ task, project: wsKey(d.run.repo) })))
    .sort((a, b) => a.task.created_at.localeCompare(b.task.created_at) || a.task.id.localeCompare(b.task.id));
  const add = (agent: Agent, project: string) => {
    if (!project) return;
    let group = groups.get(project);
    if (!group) groups.set(project, group = new Map());
    if (group.has(agent.id)) return;
    const relevant = tasks.filter((t) => t.project === project);
    const current = relevant.find(({ task }) => task.assignee === agent.id) ?? relevant.find(({ task }) => task.reviewer === agent.id);
    group.set(agent.id, { agent, project, status: agent.status, summary: current ? `${current.task.key} ${current.task.title}`.trim() : null });
  };
  for (const agent of agents) if (!isChat(agent)) add(agent, wsKey(homeOf(agent)));
  const byId = new Map(agents.map((a) => [a.id, a]));
  for (const { run, tasks: runTasks } of runs) {
    for (const id of [run.planner, ...runTasks.flatMap((t) => [t.assignee, t.reviewer])]) {
      const agent = id ? byId.get(id) : undefined;
      if (agent) add(agent, wsKey(run.repo));
    }
  }
  return new Map([...groups].sort(([a], [b]) => a.localeCompare(b)).map(([key, members]) => [key, [...members.values()].sort((a, b) => Number(pinned.has(b.agent.id)) - Number(pinned.has(a.agent.id)) || a.agent.created_at.localeCompare(b.agent.created_at) || a.agent.id.localeCompare(b.agent.id))]));
}

/** Sessions outside any project: chats and records with no home. */
export function standaloneSessions(agents: Agent[]): Agent[] {
  return agents.filter((a) => isChat(a) || !homeOf(a)).slice().sort((a, b) => a.created_at.localeCompare(b.created_at) || a.id.localeCompare(b.id));
}
