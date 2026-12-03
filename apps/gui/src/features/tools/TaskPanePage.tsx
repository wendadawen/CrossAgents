import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { api } from "../../api";
import { useAgents } from "../../state/agents";
import { useHubData } from "../../state/hub";
import { runHash } from "../../lib/routes";
import { paneRows } from "../../lib/taskPane";
import { stClass } from "../../lib/taskWord";
import { displayName } from "../../lib/text";
import type { Target } from "../../state/paneTypes";
import { ErrorBox } from "../../ui";
import { Avatar } from "../../ui/Avatar";
import workTasks from "../../ui/WorkTasks.module.css";
import { TaskDetail } from "./TaskDetail";

function Blank({ text }: { text: string }) {
  return <p className="muted small tool-blank">{text}</p>;
}

/** The routed or explicitly selected work, otherwise the execution reported by the hub. */
export function TaskPane({ follow, target, routeTask }: { follow?: string; target: Target | null; routeTask?: { run: string; task: string } }) {
  const agents = useAgents();
  const agent = agents.data?.find((a) => follow && a.id === follow);
  const execution = useHubData(() => agent ? api.agentExecution(agent.id) : Promise.resolve(null), [agent?.id], (e) => ["agent.updated", "agent.status_changed", "task.status_changed", "task.handed_off", "run.status_changed"].includes(e.type));
  const x = execution.data?.execution;
  const run = routeTask?.run ?? target?.run ?? x?.run_id;
  const task = routeTask?.task ?? target?.task ?? (target?.run ? undefined : x?.task_id);
  const detail = useHubData(() => run ? api.getRun(run) : Promise.resolve(null), [run], (e) => e.type.startsWith("run.") || e.type === "task.status_changed");
  if (run && task) return <TaskDetail key={task} taskId={task} detail={detail} agents={agents.data} />;
  if (detail.data && detail.data.run.id === run) return <div className="session-plan"><a href={runHash(detail.data.run)}>{detail.data.run.title}</a><PaneTasks run={detail.data.run} tasks={detail.data.tasks} /></div>;
  if (detail.error) return <ErrorBox error={detail.error} />;
  if (run) return <Blank text="正在读取任务。" />;
  return <Blank text="当前没有执行中的任务。" />;
}

/** The round's real tasks, one row each: key, title, who does it, the task's own state word. */
function PaneTasks({ run, tasks }: { run: Run; tasks: Task[] }) {
  const agents = useAgents();
  const rows = paneRows(run, tasks, agents.data);
  const fallback = agents.data?.find((a) => a.id === run.config.worker);
  return (
    <ul className={workTasks.tasks} aria-label="任务">
      {rows.map((r) => {
        const who = (r.doer ? agents.data?.find((a) => a.id === r.doer) : undefined) ?? fallback;
        const body = (
          <>
            <code>{r.key}</code>
            <span className={workTasks.taskName}>{r.title}</span>
            {r.after.length > 0 && <span className="chip">等 {r.after.join(", ")}</span>}
            {who && (
              <span className={workTasks.taskWho} title={r.doerNote}>
                <Avatar agent={who} size={16} />
                <span className={workTasks.taskWhoName}>{displayName(who)}</span>
              </span>
            )}
            <span className={`v3-st ${stClass(r.word.tone)}`} title={r.word.detail}>{r.word.word}</span>
          </>
        );
        return (
          <li key={r.id ?? r.key}>
            {r.id ? <a className={workTasks.task} href={runHash(run, r.id)} title={r.title}>{body}</a> : <span className={workTasks.task} title={r.title}>{body}</span>}
          </li>
        );
      })}
    </ul>
  );
}
