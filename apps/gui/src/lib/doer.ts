// Who actually does a task, as against who it was planned for. `assignee` is the session that
// holds the task now (after a quota reassignment: a session derived from the new teammate);
// `worker_template` is the teammate the plan named. People read the teammate behind a session
// ("Orion-a" is "Orion"), so a reassigned task shows the new teammate, and its hover says so.
// Pure, tested in doer.test.ts.

import type { Agent } from "@bindings/Agent";
import type { Task } from "@bindings/Task";
import { sessionOfOf } from "./relations.ts";

const find = (agents: Agent[] | undefined, id: string | null | undefined, name?: string | null): Agent | undefined => {
  if (!agents) return undefined;
  const byId = id ? agents.find((a) => a.id === id) : undefined;
  if (byId) return byId;
  const key = name?.toLowerCase();
  return key ? agents.find((a) => a.name.toLowerCase() === key) : undefined;
};

export type Doer = {
  name: string;
  /** The teammate (not its derived session), when it is in the list. */
  agent?: Agent;
  /** 「原定 Suki，额度不够改派给 Orion」, only when the planned teammate and the actual one differ. */
  note?: string;
};

/** The teammate doing the task now, or undefined while it has no session (not sent out yet). */
export function doerOf(task: Task, agents: Agent[] | undefined): Doer | undefined {
  const session = find(agents, task.assignee);
  if (!session) return undefined;
  const of = sessionOfOf(session);
  const owner = of ? find(agents, of.id, of.name) : session;
  const name = owner?.name ?? of?.name ?? session.name;
  const agent = owner ?? session;
  const planned = find(agents, task.worker_template);
  if (!planned || planned.id === agent.id || planned.name.toLowerCase() === name.toLowerCase()) return { name, agent };
  return { name, agent, note: reassignNote(task, planned.name, name) };
}

/** The reason the hub gave: the handoff card's, else the task's progress line when it speaks of it. */
function reasonOf(task: Task): string | null {
  const card = [...(task.handoffs ?? [])].reverse().find((h) => h.reason?.trim());
  if (card?.reason) return card.reason.trim();
  const progress = task.progress?.trim();
  return progress && /改派|reassign/i.test(progress) ? progress : null;
}

function reassignNote(task: Task, planned: string, actual: string): string {
  const reason = reasonOf(task);
  return reason ? `原定 ${planned}，改派给 ${actual}：${reason}` : `原定 ${planned}，改派给 ${actual}`;
}
