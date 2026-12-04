import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";
import { useClockTick } from "../../lib/clock";
import { taskOwner } from "../../lib/runTasks";
import { taskState } from "../../lib/taskState";
import { displayName } from "../../lib/text";
import { when as ago } from "../../lib/time";
import { duration } from "../../lib/workLive";
import { useActivity } from "../../state/activity";
import { Avatar } from "../../ui/Avatar";
import { StateWord } from "../../ui/StateWord";
import { TaskCardBody } from "./TaskCardBody";
import rw from "../../ui/RunWidgets.module.css";

/** Running time while it moves, else when it last changed. */
function taskTime(task: Task, live: boolean, now: number): string {
  return live ? duration(now - new Date(task.updated_at).getTime()) : ago(task.updated_at);
}

/**
 * A task as one live line — `[avatar] Rex  #a  title ……… ● 运行中 · 3m ▸` — that opens to its
 * brief, question, review, summary, changes, checks and actions.
 */
export function TaskCard({ task, run, agents, siblings, verification, open: initial = false }: { task: Task; run: Run; agents: Agent[]; siblings?: Task[]; verification?: TaskVerification; open?: boolean }) {
  const [open, setOpen] = useState(initial);
  const state = taskState(task, siblings, undefined, verification);
  const owner = taskOwner(task, run, agents);
  const doing = useActivity(task.assignee ?? "");
  const now = useClockTick(state.live);
  const line = (state.live && doing) || task.progress || task.title;

  return (
    <div className={`${rw.taskCard} ${open ? rw.open : ""}`} data-task-card={task.id}>
      <button className={rw.tcLine} onClick={() => setOpen(!open)} aria-expanded={open} title={task.title}>
        {owner ? <Avatar agent={owner} size={18} /> : <span className={rw.tcNoone} />}
        <span className={rw.tcWho}>{owner ? displayName(owner) : "—"}</span>
        <code className={rw.tcKey}>#{task.key}</code>
        {task.parent && siblings && <span className="muted small">↳ #{siblings.find((t) => t.id === task.parent)?.key ?? "?"}</span>}
        <span className={`${rw.tcTitle} ${line !== task.title ? rw.doing : ""}`}>{line}</span>
        <StateWord state={state} />
        <span className={rw.tcTime}>{taskTime(task, state.live, now)}</span>
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
      </button>
      {open && <TaskCardBody task={task} run={run} owner={owner} agents={agents} verification={verification} />}
    </div>
  );
}
