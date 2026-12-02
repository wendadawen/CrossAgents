// Pure run-item filters: which human items belong on a run page and which ones wait on the person.
// (Legacy localStorage Chinese-prefix continuity warning hack removed: all warnings now live as
// first-class TimelineEntry notices on the conversation timeline.)

import type { HumanItem } from "@bindings/HumanItem";

export function inRun(item: Pick<HumanItem, "run_id" | "from">, run: { id: string; planner: string }): boolean {
  return item.run_id ? item.run_id === run.id : item.from === run.planner;
}

export function waitingInRun(items: readonly HumanItem[], run: { id: string; planner: string }): HumanItem[] {
  return items.filter((item) => item.status === "open" && item.kind !== "notice" && inRun(item, run));
}
