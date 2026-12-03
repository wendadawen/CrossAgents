// Who is in a work group (a Leader or a teammate) and who is a one-person conversation. Only
// people in a work group go by their names; a one-person conversation is its topic, and its face
// is its vendor's mark. Pure, tested in workGroup.test.ts.

type GroupRun = {
  run: { planner: string; config?: { team?: readonly string[] } | null };
  tasks: readonly { assignee: string | null; reviewer: string | null; worker_template?: string | null; reviewer_template?: string | null }[];
};

/** Everyone in a work group: the Works' Leaders, the rounds' planners, teams and the people on their tasks. */
export function workGroupMembers(works: readonly { lead: string }[], runs: readonly GroupRun[]): Set<string> {
  const out = new Set<string>();
  const add = (id: string | null | undefined) => {
    if (id) out.add(id);
  };
  for (const w of works) add(w.lead);
  for (const { run, tasks } of runs) {
    add(run.planner);
    for (const id of run.config?.team ?? []) add(id);
    for (const t of tasks) {
      add(t.assignee);
      add(t.reviewer);
      add(t.worker_template);
      add(t.reviewer_template);
    }
  }
  return out;
}

type Named = { id: string };

/**
 * Whether the agent goes by its name: a work group's Leader or teammate, an agent made to plan
 * or review, or one another agent recruited. Anyone else is a one-person conversation.
 */
export function goesByName(agent: Named, members: ReadonlySet<string>): boolean {
  return members.has(agent.id);
}

/** What a one-person conversation is called: its topic, else 「新对话」. */
export const chatTitleOf = (agent: { topic?: string | null }) => agent.topic?.trim() || "新对话";

/** The title an agent's conversation goes by: its topic, else its name in a work group, else 「新对话」. */
export function conversationName(agent: Named & { name: string; topic?: string | null }, members: ReadonlySet<string>): string {
  const topic = agent.topic?.trim();
  if (topic) return topic;
  return goesByName(agent, members) ? agent.name : "新对话";
}

type WorkIdentity = { id: string; session_domain: "solo" | "team"; team_work_id: string | null };

type WorkRouteContext = {
  workId?: string;
  agentId?: string;
  roundId?: string;
  segmentId?: string;
  questionId?: string;
  loading: boolean;
};

/** The persisted session identity is the sole membership authority. */
export function workRouteContext(route: readonly string[], agents?: readonly WorkIdentity[]): WorkRouteContext {
  const [section, id, focus, focusId, focusRound] = route;
  if (section === "work") return { workId: id, roundId: focus, loading: false };
  if (section !== "s" || !id) return { loading: false };
  const agent = agents?.find(candidate => candidate.id === id);
  return {
    agentId: id,
    workId: agent?.session_domain === "team" ? agent.team_work_id ?? undefined : undefined,
    roundId: focus === "round" ? focusId : focus === "segment" ? focusRound : undefined,
    segmentId: focus === "segment" ? focusId : undefined,
    questionId: focus === "questions" ? focusId : undefined,
    loading: agents === undefined,
  };
}

/** Round positions are authoritative, including gaps left by deleted rounds. */
export function selectWorkRound<T extends { id: string }>(work: { runs: readonly T[]; rounds: readonly { run_id: string; round: number; deleted: boolean }[] }, roundId?: string): T | undefined {
  if (roundId) return work.runs.find(run => run.id === roundId && work.rounds.some(place => place.run_id === roundId && !place.deleted));
  const latest = work.rounds.filter(place => !place.deleted).reduce<(typeof work.rounds)[number] | undefined>((last, place) => !last || place.round > last.round ? place : last, undefined);
  return work.runs.find(run => run.id === latest?.run_id);
}
