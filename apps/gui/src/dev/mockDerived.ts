// What the mock hub derives from its state, as the real hub's `GET /v1/agents` and `/v1/info` do.
import type { Agent } from "@bindings/Agent";
import type { AgentRelations } from "../lib/relations";
import { turnStat } from "../lib/diff";
import { worksInCheckout } from "../lib/runMode";
import { turnsOf } from "../lib/transcriptFold";
import type { MockState } from "./mockState";

export { turnStat, turnsOf };

export function relationsFor(state: MockState, agent: Agent): { now: AgentRelations["now"] } {
  const x = state.executions?.[agent.id];
  if (x) { const kind = x.role === "lead" ? "lead" : x.role === "reviewer" ? "reviewing" : "working"; return { now: { kind, run_id: x.run_id, run_title: x.run_title, task_key: kind === "lead" ? null : x.task_key } }; }
  const live = new Set(["planning", "awaiting_approval", "running", "paused"]);
  const led = state.runs.find((d) => d.run.planner === agent.id && live.has(d.run.status));
  if (led) return { now: { kind: "lead", run_id: led.run.id, run_title: led.run.title, task_key: null } };
  return { now: null };
}

export function activityCounts(s: MockState) {
  const approvalRunIds = new Set<string>();
  let openQuestions = 0;
  for (const q of s.questions) {
    if (q.status !== "open" || q.kind === "notice") continue;
    openQuestions += 1;
    if (q.action === "approval" && q.run_id && !q.task_id) approvalRunIds.add(q.run_id);
  }
  let waitingRuns = 0;
  let runningRuns = 0;
  for (const d of s.runs) {
    const r = d.run;
    if (r.status === "running" || r.status === "planning") {
      runningRuns += 1;
    } else if (
      r.status === "awaiting_approval" &&
      (r.config?.policy?.plan_approval ?? "required") === "required" &&
      !r.config?.auto_approve &&
      !approvalRunIds.has(r.id)
    ) {
      waitingRuns += 1;
    } else if (r.status === "completed" && !r.landed && worksInCheckout(r) && !r.nothing_to_land) {
      waitingRuns += 1;
    }
  }
  let runningAgents = 0;
  for (const a of s.agents) {
    if (!a.archived_at && (a.status === "running" || a.status === "starting")) runningAgents += 1;
  }
  return { waiting_count: openQuestions + waitingRuns, running_count: Math.max(runningAgents, runningRuns) };
}
