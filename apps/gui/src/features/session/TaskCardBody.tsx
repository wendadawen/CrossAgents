import { type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { runHash } from "../../lib/routes";
import { displayName, sessionHref } from "../../lib/text";
import { openTaskTurn, useTaskTranscript } from "../../lib/useTaskTranscript";
import { FileScopeProvider, Prose } from "../../ui/Prose";
import { TaskChanges } from "../../ui/TaskChanges";
import rw from "../../ui/RunWidgets.module.css";

export function TaskCardBody({ task, run, owner, agents }: { task: Task; run: Run; owner?: Agent; agents: Agent[] }) {
  const report = task.report;
  const failedChecks = report.checks.filter((c) => !c.passed);
  const reviewer = task.reviewer ? agents.find((a) => a.id === task.reviewer) : undefined;
  const workerTranscript = useTaskTranscript(task.assignee ?? undefined);
  return (
    <FileScopeProvider value={task.worktree ? { kind: "task", run: run.id, task: task.id } : { kind: "run", run: run.id }}>
      <div className={rw.tcBody}>
        <TcSection title="要做什么">
          <div className={rw.tcGoal}>
            <Prose text={task.spec.goal} />
          </div>
        </TcSection>
        {report.question && (
          <TcSection title="提问" tone="warn">
            <Prose text={report.question} />
          </TcSection>
        )}
        {report.failure && (
          <TcSection title={task.status === "stalled" ? "做不下去的原因" : "失败原因"} tone="danger">
            <div className="pre small">{report.failure}</div>
          </TcSection>
        )}
        {report.review && (
          <TcSection title={reviewer ? `${displayName(reviewer)} 的审查意见` : "审查意见"}>
            <Prose text={report.review} />
          </TcSection>
        )}
        {report.summary && (
          <TcSection title="总结">
            <Prose text={report.summary} />
          </TcSection>
        )}
        <TaskChanges
          task={task}
          agents={agents}
          entries={workerTranscript.data?.entries}
          onOpenTurn={openTaskTurn}
          title={(children) => <TcSection title="改动">{children}</TcSection>}
        />
        {report.checks.length > 0 && (
          <TcSection title="验收">
            {failedChecks.length ? (
              failedChecks.map((c, i) => (
                <details key={i} className={rw.checkResult} open={i === 0}>
                  <summary>
                    <span className={rw.fail}>✕</span> <code>{c.command}</code> <span className="muted small">exit {c.exit_code ?? "—"}</span>
                  </summary>
                  <pre>{c.output || "（无输出）"}</pre>
                </details>
              ))
            ) : (
              <span className="small">
                <span className={rw.pass}>✓</span> {report.checks.length} 条验收命令都通过了
              </span>
            )}
          </TcSection>
        )}
        <div className={rw.tcActions}>
          {owner && <a href={sessionHref(owner, run.id)}>打开 {displayName(owner)}</a>}
          <a href={runHash(run, task.id)}>任务详情</a>
          {task.attempts > 1 && <span className="muted">第 {task.attempts} 次尝试</span>}
        </div>
      </div>
    </FileScopeProvider>
  );
}

function TcSection({ title, tone, children }: { title: string; tone?: "warn" | "danger"; children: ReactNode }) {
  return (
    <section className={`${rw.tcSection} ${tone ? rw[tone] : ""}`}>
      <h4>{title}</h4>
      {children}
    </section>
  );
}
