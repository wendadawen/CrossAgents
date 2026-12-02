import { type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Task } from "@bindings/Task";
import { api } from "../../api";
import { ChangeStat } from "../../ui/DiffView";
import { useHubData } from "../../state/hub";
import { sumStats } from "../../lib/diff";
import { clock } from "../../lib/time";
import { openTool } from "../../state/panes";
import { DiffStat } from "../../ui/Prose";

/**
 * What a task changed: every turn of its worker that changed files, summed, each one opening
 * its diff in the tool column; then the task's diff stat against the integration branch.
 * An old execution session's turns are not listed (it is not among the agents): only the stat stays.
 */
export function TaskChanges({ task, agents, title }: { task: Task; agents: Agent[]; title: (children: ReactNode) => ReactNode }) {
  const worker = task.assignee ? agents.find((a) => a.id === task.assignee) : undefined;
  const transcript = useHubData(
    () => (worker ? api.transcript(worker.id) : Promise.resolve(undefined)),
    [worker?.id],
    (e) => !!worker && (e.type === "agent.turn_diff" || e.type === "agent.turn_completed") && e.data.id === worker.id,
  );
  // The worker is a teammate whose conversation holds its other tasks too: only the turns of
  // this task's segment, from its first run on it to its last one's end, are this task's.
  const own = (task.runs ?? []).filter((r) => r.agent === worker?.id);
  const from = own[0]?.started_at;
  const to = own.length && own[own.length - 1].ended_at ? own[own.length - 1].ended_at! : undefined;
  const inSegment = (sent: string) => (!from || sent >= from) && (!to || sent <= to);
  const turns = (transcript.data?.entries ?? [])
    .filter((e): e is Extract<typeof e, { kind: "turn" }> => e.kind === "turn" && !!e.started_at && inSegment(e.sent_at))
    .map((turn, i) => ({ turn, n: i + 1 }));
  const changed = turns.filter((x) => x.turn.diff);
  const diffStat = task.report.diff_stat;
  if (!changed.length && !diffStat) return null;
  const total = sumStats(changed.map((x) => x.turn.diff!));
  return title(
    <div className="task-turns">
      {worker && changed.length > 0 && (
        <>
          <div className="tt-total small">
            ✎ {changed.length} 轮改了 {total.files.length} 个文件 <ChangeStat files={[total]} />
          </div>
          {changed.map(({ turn, n }) => (
            <button key={turn.message_id} className="tt-row" onClick={() => openTool("changes", { agent: worker.id, turn: turn.message_id })} title="查看改动">
              <span className="tt-n">第 {n} 轮</span>
              <span className="muted">{clock(turn.completed_at ?? turn.started_at!)}</span>
              <span className="tt-files">{turn.diff!.files.map((f) => f.path.split("/").pop()).join(" · ")}</span>
              <ChangeStat files={[turn.diff!]} />
              <span className="disclosure" aria-hidden="true">
                ▸
              </span>
            </button>
          ))}
        </>
      )}
      {diffStat && (
        <details className="tt-stat" open={!changed.length}>
          <summary className="small muted">对集成分支的 diff stat</summary>
          <DiffStat text={diffStat} />
        </details>
      )}
    </div>,
  );
}
