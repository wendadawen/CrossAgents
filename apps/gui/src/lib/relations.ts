// What an agent is doing right now, in words. `GET /v1/agents` carries, on each agent, `now`
// (the run it leads, or the task it works on or reviews; null when idle). Every field is read
// structurally and is optional: no relation, the raw name.

export type RelationKind = "lead" | "working" | "reviewing";

export type AgentNow = { kind: RelationKind; run_id: string; run_title: string; task_key: string | null };

/** The fields the GUI reads beside the generated `Agent` binding. */
export type AgentRelations = {
  now?: AgentNow | null;
};

const KINDS: readonly RelationKind[] = ["lead", "working", "reviewing"];

/** The agent's `now`, when the hub sent a well-formed one; null for idle, undefined when absent. */
export function nowOf(agent: unknown): AgentNow | null | undefined {
  const raw = (agent as { now?: unknown } | null | undefined)?.now;
  if (raw === null) return null;
  if (!raw || typeof raw !== "object") return undefined;
  const n = raw as Partial<AgentNow>;
  if (!n.kind || !KINDS.includes(n.kind)) return undefined;
  return {
    kind: n.kind,
    run_id: typeof n.run_id === "string" ? n.run_id : "",
    run_title: typeof n.run_title === "string" ? n.run_title : "",
    task_key: typeof n.task_key === "string" && n.task_key ? n.task_key : null,
  };
}

/** The relation kind, or "idle"; undefined when the hub says nothing. */
export function relationKind(agent: unknown): RelationKind | "idle" | undefined {
  const now = nowOf(agent);
  if (now === undefined) return undefined;
  return now ? now.kind : "idle";
}

/** 「Leader，<轮标题>」/「在做 #key」/「在审 #key」/「空闲」; "" when the hub does not say. */
export function relationText(agent: unknown): string {
  const now = nowOf(agent);
  if (now === undefined) return "";
  if (now === null) return "空闲";
  const key = now.task_key ? ` #${now.task_key}` : "";
  switch (now.kind) {
    case "lead":
      return now.run_title ? `Leader，${now.run_title}` : "Leader";
    case "working":
      return key ? `在做${key}` : `在做 ${now.run_title}`.trim();
    case "reviewing":
      return key ? `在审${key}` : `在审 ${now.run_title}`.trim();
  }
}
