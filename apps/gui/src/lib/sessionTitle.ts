import type { RosterEntry } from "@bindings/RosterEntry";
import type { Work } from "@bindings/Work";

/** The editable product identity and its actual persisted value, independent of its display label. */
export type SessionTitle =
  | { kind: "soloTopic"; agentId: string; value: string }
  | { kind: "workTitle"; workId: string; value: string }
  | { kind: "memberName"; agentId: string; value: string };

/** The roster's persisted domain owns the agent identity; historical topics cannot name members. */
export function agentSessionTitle(agent: Pick<RosterEntry, "id" | "session_domain" | "name" | "topic">): Exclude<SessionTitle, { kind: "workTitle" }> {
  return agent.session_domain === "solo"
    ? { kind: "soloTopic", agentId: agent.id, value: agent.topic ?? "" }
    : { kind: "memberName", agentId: agent.id, value: agent.name };
}

export function workSessionTitle(work: Pick<Work, "id" | "title">): Extract<SessionTitle, { kind: "workTitle" }> {
  return { kind: "workTitle", workId: work.id, value: work.title };
}

export function sessionTitleText(title: SessionTitle): string {
  switch (title.kind) {
    case "soloTopic": return title.value.trim() || "新对话";
    case "workTitle": return title.value.trim() || "对话";
    case "memberName": return title.value;
  }
}

/** Returns undefined for a no-op; the empty string is a real solo-topic change. */
export function sessionTitleChange(title: SessionTitle, draft: string): string | undefined {
  const next = draft.trim();
  if (next === title.value.trim() || (!next && title.kind !== "soloTopic")) return undefined;
  return next;
}
