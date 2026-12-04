import { type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";
import { executionOutcome, verificationOutcome } from "../../lib/executionOutcome";
import { runHash } from "../../lib/routes";
import { displayName, sessionHref } from "../../lib/text";
import { FileScopeProvider, Prose } from "../../ui/Prose";
import rw from "../../ui/RunWidgets.module.css";

export function TaskCardBody({ task, run, owner, agents, verification }: { task: Task; run: Run; owner?: Agent; agents: Agent[]; verification?: TaskVerification }) {
  const report = task.report;
  const evidence = verificationOutcome(task, verification);
  const reviewer = task.reviewer ? agents.find((a) => a.id === task.reviewer) : undefined;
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
        {(report.summary || report.checks.length > 0 || report.verified_sha || report.forced || report.interrupted || report.unchecked || task.status === "passed" || task.status === "merged") && (
          <TcSection title="验收">
            <span className={`small state ${evidence.tone}`} data-verification={evidence.kind} title={evidence.detail}>{evidence.word}</span>
            {report.forced && <p className="small">{report.forced}</p>}
            {report.checks.map((check, i) => {
              const outcome = executionOutcome(check);
              return (
                <details key={check.execution_id ?? i} className={rw.checkResult} open={outcome.kind !== "passed"} data-execution-outcome={outcome.kind}>
                  <summary title={check.execution_id ?? undefined}>
                    <span className={outcome.kind === "passed" ? rw.pass : outcome.tone === "danger" ? rw.fail : "muted"}>{outcome.kind === "passed" ? "✓" : outcome.tone === "danger" ? "✕" : "○"}</span>
                    <code>{check.command}</code> <span className="small">{outcome.word}</span>
                  </summary>
                  <p className="muted small">{outcome.detail}</p>
                  <pre>{check.output || "（无输出）"}</pre>
                </details>
              );
            })}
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
