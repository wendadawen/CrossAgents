// Workspaces: the repositories the hub works in. The hub has no project registry yet, so they
// are derived from what it records: each run's `repo`, and each agent's `home` — the workspace
// it belongs to, wherever it works now (a task's worktree, say).

import { useSyncExternalStore } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import { ACTIVE_RUN, useRunTree } from "./runTree";
import { api } from "../api";
import { useSharedHubResource } from "./hubCacheStore";
import { useWorks } from "./hub";
import { useFeatureSupport } from "../lib/features";
import { registerHostScoped, scopedStorageKey } from "../lib/hostScope";
import { CHATS, homeOf, isChat, projectMembers, standaloneSessions, wsKey, wsName } from "../lib/projectView";
export { CHATS };
import { useAgents } from "./agents";
export type Workspace = {
  key: string;
  path: string;
  name: string;
  /** Newest first. */
  runs: RunDetail[];
  agents: Agent[];
};

export function useWorkspaces() {
  const tree = useRunTree();
  const agents = useAgents();
  const workSupport = useFeatureSupport("work");
  const works = useWorks(!workSupport.known || (workSupport.show && !workSupport.disabled));
  const runs = tree.data ?? [];
  const all = agents.data ?? [];
  const workList = works.data ?? [];
  const archivedWorkIds = new Set(workList.filter((w) => !!w.archived_at).map((w) => w.id));
  const byId = new Map(all.map((a) => [a.id, a]));
  const activeRuns = runs.filter(
    (d) => (!d.run.work_id || !archivedWorkIds.has(d.run.work_id)) && !(d.run.planner && byId.get(d.run.planner)?.archived_at),
  );
  const leadIds = new Set<string>(workList.map((w) => w.lead));
  for (const { run } of runs) if (run.planner) leadIds.add(run.planner);
  const executorIds = new Set<string>();
  for (const { tasks } of runs) {
    for (const t of tasks) {
      if (t.assignee) executorIds.add(t.assignee);
      if (t.reviewer) executorIds.add(t.reviewer);
    }
  }
  const map = new Map<string, Workspace>();
  const get = (path: string) => {
    const key = wsKey(path);
    let ws = map.get(key);
    if (!ws) {
      ws = { key, path, name: wsName(path), runs: [], agents: [] };
      map.set(key, ws);
    }
    return ws;
  };

  for (const w of workList) if (!w.archived_at && w.repo) get(w.repo);
  for (const d of activeRuns) get(d.run.repo).runs.push(d);
  const liveAgents = all.filter((a) => !a.archived_at);
  const members = projectMembers(liveAgents, activeRuns);
  for (const agent of liveAgents) {
    if (!isChat(agent) && homeOf(agent) && (!executorIds.has(agent.id) || leadIds.has(agent.id) || !!agent.topic)) {
      get(homeOf(agent));
    }
  }
  for (const [key, rows] of members) {
    const ws = map.get(key);
    if (ws) ws.agents = rows.map((row) => row.agent);
  }
  const list = [...map.values()].sort((a, b) => a.key.localeCompare(b.key));
  return { list, standalone: standaloneSessions(liveAgents), loaded: !!tree.data && !!agents.data, tree, agents };
}

/** All project runs, including old runs and those without a source or plan. */
export function useProjectRuns(key: string) {
  return useSharedHubResource(
    key ? `projectRuns:${key}` : null,
    async () => {
      const { runs } = await api.listRuns();
      return Promise.all(runs.filter((run) => wsKey(run.repo) === wsKey(key)).map((run) => api.getRun(run.id)));
    },
    (e) => e.type.startsWith("run.") || e.type === "task.status_changed" || e.type === "task.handed_off",
  );
}

/** The group of chats outside any project; not a repository, so never offered as a workspace. */
// Sentinel workspace key for single-person chats without a project folder (defined in lib/projectView.ts).

/**
 * A conversation rather than Work: a chat outside any project, one started in a project (chats
 * are titled by their topic; the planners and workers Work starts are not), or a teammate a
 * conversation recruited.
 */
export function isConversation(agent: Agent, byId: Map<string, Agent>): boolean {
  const seen = new Set<string>();
  for (let a: Agent | undefined = agent; a && !seen.has(a.id); ) {
    if (isChat(a) || a.topic) return true;
    seen.add(a.id);
    const by: unknown = (a.config as Record<string, unknown> | null)?.spawned_by_agent;
    a = typeof by === "string" ? byId.get(by) : undefined;
  }
  return false;
}

/** The project a conversation works in, if it has one. */
export const projectOf = (agent: Agent) => (isChat(agent) ? undefined : wsName(homeOf(agent)));

export const liveRuns =(ws: Workspace) => ws.runs.filter((d) => ACTIVE_RUN.includes(d.run.status)).length;

// ---- The selected workspace ("" = all), remembered per browser. -------------------------

const STORAGE = "crossagents.workspace";
const listeners = new Set<() => void>();

function loadSelectedWorkspace(): string {
  try {
    return typeof localStorage === "undefined" ? "" : (localStorage.getItem(scopedStorageKey(STORAGE)) ?? "");
  } catch {
    return "";
  }
}

let selected = loadSelectedWorkspace();

function subscribeWorkspace(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSelectedWorkspace(): string {
  return selected;
}

registerHostScoped({
  onSwitch: () => {
    selected = loadSelectedWorkspace();
    listeners.forEach((l) => l());
  },
  onRemoved: (hostId) => {
    try {
      localStorage.removeItem(scopedStorageKey(STORAGE, hostId));
    } catch {
      // Ignore storage cleanup errors.
    }
  },
});

export function selectWorkspace(key: string) {
  selected = key;
  try {
    localStorage.setItem(scopedStorageKey(STORAGE), key);
  } catch {
    // Storage may be unavailable; the choice then lasts for this page only.
  }
  listeners.forEach((l) => l());
}

export function useSelectedWorkspace(): string {
  return useSyncExternalStore(subscribeWorkspace, getSelectedWorkspace);
}
