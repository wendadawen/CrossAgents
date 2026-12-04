import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import { taskState } from "../../lib/taskState";
import { agentName, sessionHref } from "../../lib/text";
import { full as time, when as ago } from "../../lib/time";
import { StateWord } from "../../ui/StateWord";
import { TaskRuns } from "../../ui/TaskRuns";
import rw from "../../ui/RunWidgets.module.css";

export function TaskExecutionOverview({ task, detail, agents }: { task: Task; detail: RunDetail; agents?: Agent[] }) {
  const current = detail.task_verification?.[task.id];
  const historyAgents = [...new Set((task.runs ?? []).map((attempt) => attempt.agent).filter((agent): agent is string => Boolean(agent)))];
  return (
    <>
      <div className={`row ${rw.gap}`}>
        <code>#{task.key}</code>
        <StateWord state={taskState(task, detail.tasks, undefined, current)} />
      </div>
      <h3 className={rw.title}>{task.title}</h3>
      {historyAgents.length > 0 && <div className="row small">
        {historyAgents.map((agent) => (
          <a key={agent} href={`#/s/${encodeURIComponent(agent)}/segment/${encodeURIComponent(task.id)}/${encodeURIComponent(detail.run.id)}`}>{agentName(agents, agent)} · 执行记录</a>
        ))}
      </div>}
      <dl className={`${rw.kv} small`}>
        <dt>执行</dt>
        <dd>
          {task.assignee ? <a href={sessionHref(task.assignee, detail.run.id)}>{agentName(agents, task.assignee)}</a> : "—"}
        </dd>
        {task.reviewer && (
          <>
            <dt>审查</dt>
            <dd>
              <a href={sessionHref(task.reviewer, detail.run.id)}>{agentName(agents, task.reviewer)}</a>
            </dd>
          </>
        )}
        <dt>尝试</dt>
        <dd>
          {task.attempts}
          {task.nudges > 0 && <span className="muted"> · 提醒 {task.nudges} 次</span>}
        </dd>
        <dt>分支</dt>
        <dd>{task.branch ? <code>{task.branch}</code> : "—"}</dd>
        <dt>更新</dt>
        <dd title={time(task.updated_at)}>{ago(task.updated_at)}</dd>
      </dl>

      {/* Run count and how each run ended. */}
      <TaskRuns task={task} />
    </>
  );
}
