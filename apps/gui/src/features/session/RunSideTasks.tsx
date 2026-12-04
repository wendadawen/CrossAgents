import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { TaskDetail } from "./RunSideTaskDetail";
import { planWaitsForPerson } from "../../lib/policy";
import { Avatar } from "../../ui/Avatar";
import { displayName } from "../../lib/text";
import { stClass } from "../../lib/taskWord";
import { RailSection } from "./RailSection";
import type { Line } from "./types";
import { Dot } from "../../ui/Dot";
import workTasks from "../../ui/WorkTasks.module.css";
import workStyles from "./WorkSide.module.css";

function TaskLines({ lines, selected, narrow }: { lines: Line[]; selected?: string; narrow: boolean }) {
  if (!lines.length) return null;
  const listCls = `${workTasks.tasks} ${narrow ? workTasks.tasksNarrow : workTasks.tasksInRail}`;
  const itemCls = `${workTasks.task} ${narrow ? workTasks.taskNarrow : ""}`.trim();
  return (
    <ul className={listCls} aria-label="任务">
      {lines.map((l) => {
        const body = (
          <>
            <span className={workTasks.taskName}>{l.title}</span>
            {l.who && (
              <span className={workTasks.taskWho}>
                <Avatar agent={l.who} size={16} />
                <span className={workTasks.taskWhoName}>{displayName(l.who)}</span>
              </span>
            )}
            <span className={`v3-st ${stClass(l.word.tone)}`} role="status" aria-label={l.word.word}>{l.word.tone === "act" ? <Dot status="doing" label={l.word.word} /> : l.word.word}</span>
          </>
        );
        return (
          <li key={l.key}>
            {l.href ? (
              <a
                className={`${itemCls} ${selected === l.key ? workTasks.taskOn : ""}`.trim()}
                href={l.href}
                title={l.tip}
                aria-current={selected === l.key ? "true" : undefined}
              >
                {body}
              </a>
            ) : (
              <span className={itemCls} title={l.tip}>
                {body}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/** The task route controls both the task detail and selected row in the round's task list. */
export function RunSideTasks({ run, tasks, lines, activity, loading, agents, narrow, selectedTask, detail }: {
  run: Run;
  tasks: Task[];
  lines: Line[];
  activity?: ExecutionActivity;
  loading: boolean;
  agents?: Agent[];
  narrow: boolean;
  selectedTask?: string;
  detail: { data?: RunDetail; error?: string };
}) {
  const approvingPlan = !tasks.length && run.status === "awaiting_approval" && planWaitsForPerson(run);
  const selected = tasks.find((t) => t.id === selectedTask || t.key === selectedTask)?.id;

  return (
    <>
      {selectedTask && <TaskDetail key={selectedTask} taskId={selectedTask} detail={detail} agents={agents} />}
      {!approvingPlan && <RailSection id="run-tasks" title="任务" aside={lines.length > 0 ? `${lines.length} 个` : undefined} defaultOpen>
        {lines.length > 0 ? (
          <TaskLines lines={lines} selected={selected} narrow={narrow} />
        ) : (
          <p className={workStyles.workEmpty}>{loading ? "加载中…" : run.status === "planning" && activity === "working" ? "Leader 正在拆解计划，暂未生成任务" : "暂无任务"}</p>
        )}
      </RailSection>}
    </>
  );
}
