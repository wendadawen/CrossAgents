import { type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Task } from "@bindings/Task";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import { ChangeStat } from "./DiffView";
import { sumStats } from "../lib/diff";
import { clock } from "../lib/time";
import { DiffStat } from "./Prose";
import rw from "./RunWidgets.module.css";

/**
 * What a task changed: every turn of its worker that changed files, summed, then the task's diff stat against the integration branch.
 * An old execution session's turns are not listed (it is not among the agents): only the stat stays.
 */
export function TaskChanges({
  task,
  agents,
  entries,
  title,
}: {
  task: Task;
  agents: Agent[];
  entries?: TimelineEntry[];
  title: (children: ReactNode) => ReactNode;
}) {
  const worker = task.assignee ? agents.find((a) => a.id === task.assignee) : undefined;
  const own = (task.runs ?? []).filter((r) => r.agent === worker?.id);
  const from = own[0]?.started_at;
  const to = own.length && own[own.length - 1].ended_at ? own[own.length - 1].ended_at! : undefined;
  const inSegment = (sent: string) => (!from || sent >= from) && (!to || sent <= to);
  const turns = (entries ?? [])
    .filter((e): e is Extract<typeof e, { kind: "turn" }> => e.kind === "turn" && !!e.started_at && inSegment(e.sent_at))
    .map((turn, i) => ({ turn, n: i + 1 }));
  const changed = turns.filter((x) => x.turn.diff);
  const diffStat = task.report.diff_stat;
  if (!changed.length && !diffStat) return null;
  const total = sumStats(changed.map((x) => x.turn.diff!));
  return title(
    <div className={rw.taskTurns}>
      {worker && changed.length > 0 && (
        <>
          <div className={`${rw.ttTotal} small`}>
            ✎ {changed.length} 轮改了 {total.files.length} 个文件 <ChangeStat files={[total]} />
          </div>
          {changed.map(({ turn, n }) => (
            <div key={turn.message_id} className={rw.ttRow}>
              <span className={rw.ttN}>第 {n} 轮</span>
              <span className="muted">{clock(turn.completed_at ?? turn.started_at!)}</span>
              <span className={rw.ttFiles}>{turn.diff!.files.map((f) => f.path.split("/").pop()).join(" · ")}</span>
              <ChangeStat files={[turn.diff!]} />
            </div>
          ))}
        </>
      )}
      {diffStat && (
        <details className={rw.ttStat} open={!changed.length}>
          <summary className="small muted">对集成分支的 diff stat</summary>
          <DiffStat text={diffStat} />
        </details>
      )}
    </div>,
  );
}
