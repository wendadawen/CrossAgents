import { useEffect, useRef, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import { useTaskTranscript } from "../../lib/useTaskTranscript";
import { parseHash, replaceNavigate } from "../../state/router";
import { taskTone } from "../../lib/status";
import { agentName, sessionHref } from "../../lib/text";
import { full as time, when as ago } from "../../lib/time";
import { ErrorBox, StatusChip } from "../../ui";
import { HandoffChain } from "../../ui/Handoff";
import { SpecView } from "../../ui/PlanTasks";
import { FileScopeProvider, Prose } from "../../ui/Prose";
import { TaskChanges } from "../../ui/TaskChanges";
import { TaskRuns } from "../../ui/TaskRuns";
import styles from "./WorkSide.module.css";
import rw from "../../ui/RunWidgets.module.css";

/** A task's details: who, attempts, failure, question, review, summary, changes, checks, spec. */
export function TaskDetail({ taskId, detail, agents }: { taskId: string; detail: { data?: RunDetail | null; error?: string }; agents?: Agent[] }) {
  const dismissRequest = () => {
    const route = parseHash(window.location.hash);
    replaceNavigate(...route.slice(0, route[0] === "work" ? 3 : 4));
  };
  const ref = useRef<HTMLDivElement>(null);
  const task = detail.data?.tasks.find((t) => t.id === taskId || t.key === taskId);
  const historyAgents = [...new Set((task?.runs ?? []).map((attempt) => attempt.agent).filter((agent): agent is string => Boolean(agent)))];
  const workerTranscript = useTaskTranscript(task?.assignee ?? undefined);

  useEffect(() => { ref.current?.scrollIntoView({ block: "nearest" }); }, [taskId]);

  return (
    <div className={styles.taskDetail} ref={ref} data-task-detail={taskId}>
      <button type="button" className="ghost small" onClick={dismissRequest}>返回任务列表</button>
      {!detail.data && (detail.error ? <ErrorBox error={detail.error} /> : <p className="muted">加载中…</p>)}
      {detail.data && !task && <ErrorBox error={`未找到任务 ${taskId}`} />}
      {task && (
        // Paths in the task's words are its worktree's; once that is gone, the run's branch has them.
        <FileScopeProvider value={task.worktree ? { kind: "task", run: detail.data!.run.id, task: task.id } : { kind: "run", run: detail.data!.run.id }}>
          <div className={`row ${rw.gap}`}>
            <code>#{task.key}</code>
            <StatusChip status={task.status} tone={taskTone(task.status)} />
            {task.status === "passed" && task.report.checks.some((c) => !c.passed) && <span className="chip danger">验收未过</span>}
          </div>
          <h3 className={rw.title}>{task.title}</h3>
          {historyAgents.length > 0 && <div className="row small">
            {historyAgents.map((agent) => (
              <a key={agent} href={`#/s/${encodeURIComponent(agent)}/segment/${encodeURIComponent(task.id)}/${encodeURIComponent(detail.data!.run.id)}`}>{agentName(agents, agent)} · 执行记录</a>
            ))}
          </div>}
          <dl className={`${rw.kv} small`}>
            <dt>执行</dt>
            <dd>
              {task.assignee ? <a href={sessionHref(task.assignee, detail.data?.run.id)}>{agentName(agents, task.assignee)}</a> : "—"}
            </dd>
            {task.reviewer && (
              <>
                <dt>审查</dt>
                <dd>
                  <a href={sessionHref(task.reviewer, detail.data?.run.id)}>{agentName(agents, task.reviewer)}</a>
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

          {task.handoffs.length > 0 && (
            <Section title="交接">
              <HandoffChain handoffs={task.handoffs} agents={agents} open={task.handoffs[task.handoffs.length - 1].id} />
            </Section>
          )}
          {task.report.failure && <Section title="失败原因">{<div className="item-error">{task.report.failure}</div>}</Section>}
          {task.report.question && (
            <Section title="Worker 的问题">
              <div className={rw.msgCard}>
                <Prose text={task.report.question} />
              </div>
            </Section>
          )}
          {task.report.review && (
            <Section title="审查意见">
              <div className={rw.msgCard}>
                <Prose text={task.report.review} />
              </div>
            </Section>
          )}
          <Section title="Worker 总结">
            {task.report.summary ? (
              <div className={rw.msgCard}>
                <Prose text={task.report.summary} />
              </div>
            ) : (
              <p className="muted small">还没有提交。</p>
            )}
          </Section>
          {task.report.result !== undefined && (
            <details><summary>执行结果</summary><pre>{JSON.stringify(task.report.result, null, 2)}</pre></details>
          )}
          <TaskChanges task={task} agents={agents ?? []} entries={workerTranscript.data?.entries} title={(children) => <Section title="改动">{children}</Section>} />
          <Section title="验收">
            {task.report.checks.length ? (
              task.report.checks.map((check, i) => (
                <details className={rw.checkResult} key={i} open={!check.passed}>
                  <summary>
                    <span className={check.passed ? rw.pass : rw.fail}>{check.passed ? "✓" : "✗"}</span>
                    <code>{check.command}</code>
                    <span className="muted small">exit {check.exit_code ?? "—"}</span>
                  </summary>
                  <pre>{check.output || "（无输出）"}</pre>
                </details>
              ))
            ) : (
              <p className="muted small">还没有运行验收。</p>
            )}
          </Section>
          <Section title="规格">
            <SpecView spec={task.spec} />
          </Section>
        </FileScopeProvider>
      )}
    </div>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h2>{title}</h2>
      {children}
    </section>
  );
}
