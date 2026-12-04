// The roster carries the active claim. Other endpoints return a plain Agent.
import type { Agent } from "@bindings/Agent";
import type { RosterEntry } from "@bindings/RosterEntry";
import type { NowKind } from "@bindings/NowKind";

type RelationSubject = Pick<Agent, "name"> & Partial<Pick<RosterEntry, "now">>;

/** The relation kind, or "idle"; undefined when the hub says nothing. */
export function relationKind(agent: RelationSubject): NowKind | "idle" | undefined {
  const now = agent.now;
  if (now === undefined) return undefined;
  return now ? now.kind : "idle";
}

/** 「Leader，<轮标题>」/「在做 #key」/「在审 #key」/「空闲」; "" when the hub does not say. */
export function relationText(agent: RelationSubject): string {
  const now = agent.now;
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
