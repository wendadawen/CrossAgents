import type { ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { Run } from "@bindings/Run";
import type { TaskSpec } from "@bindings/TaskSpec";
import { agentLine, agentModel } from "../lib/brands";
import { relationText } from "../lib/relations";
import { sessionHref } from "../lib/text";
import { List } from ".";
import { Avatar } from "./Avatar";
import rw from "./RunWidgets.module.css";
import workTasks from "./WorkTasks.module.css";

/** The planned tasks, each with the teammate it is assigned to; specs folded away. */
export function PlanTasks({ run, agents, pick }: { run: Run; agents?: Agent[]; pick?: (task: PlannedTask) => ReactNode }) {
  const byId = (id: string | null) => (id ? agents?.find((a) => a.id === id) : undefined);
  const fallback = agents?.find((a) => a.id === run.config.worker);
  return (
    <div className={workTasks.tasks}>
      {run.plan.map((task, i) => {
        const worker = byId(task.assignee);
        const reviewer = byId(task.reviewer);
        return (
          <div className={rw.planTask} key={task.key}>
            <div className={rw.planTaskHead}>
              <span className="muted">{i + 1}.</span>
              <code>{task.key}</code>
              <span className={rw.planTitle}>{task.title}</span>
              {task.depends_on.length > 0 && <span className="chip">等 {task.depends_on.join(", ")}</span>}
              <span className="spacer" />
              {pick ? (
                pick(task)
              ) : worker ? (
                <Who agent={worker} roundId={run.id} />
              ) : (
                <span className={`${rw.whoChip} ${rw.whoChipDefault}`} title="未指定，交给默认队员">
                  {fallback ? <Avatar agent={fallback} size={18} /> : null}
                  {fallback ? fallback.name : (task.assignee ?? "默认")}
                  <span className="muted">· 默认</span>
                </span>
              )}
              {reviewer && <Who agent={reviewer} roundId={run.id} label="审" />}
            </div>
            <details>
              <summary>规格</summary>
              <SpecView spec={task.spec} />
            </details>
          </div>
        );
      })}
    </div>
  );
}

/** A teammate as a small chip: avatar, name, what it is doing now (else its note or model). */
function Who({ agent, label, roundId }: { agent: Agent; label?: string; roundId: string }) {
  return (
    <a className={rw.whoChip} href={sessionHref(agent, roundId)} title={agentLine(agent)}>
      {label && <span className={rw.whoLabel}>{label}</span>}
      <Avatar agent={agent} size={18} />
      {agent.name}
      <span className="muted">{relationText(agent) || agentModel(agent)}</span>
    </a>
  );
}

export function SpecView({ spec }: { spec: TaskSpec }) {
  return (
    <dl className={`${rw.kv} ${rw.spaced}`}>
      <dt>目标</dt>
      <dd className="pre">{spec.goal}</dd>
      <dt>允许修改</dt>
      <dd>
        <List items={spec.scope.allow} empty="不限" />
      </dd>
      {spec.scope.deny.length > 0 && (
        <>
          <dt>禁止修改</dt>
          <dd>
            <List items={spec.scope.deny} />
          </dd>
        </>
      )}
      {spec.interfaces.length > 0 && (
        <>
          <dt>接口</dt>
          <dd>
            <List items={spec.interfaces} />
          </dd>
        </>
      )}
      <dt>验收命令</dt>
      <dd>
        <List items={spec.acceptance} empty="无" />
      </dd>
      {spec.references.length > 0 && (
        <>
          <dt>参考</dt>
          <dd>
            <List items={spec.references} />
          </dd>
        </>
      )}
    </dl>
  );
}
