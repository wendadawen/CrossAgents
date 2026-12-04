import { useEffect, useRef, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import { useTaskTranscript } from "../../lib/useTaskTranscript";
import { parseHash, replaceNavigate } from "../../state/router";
import { verificationOutcome } from "../../lib/executionOutcome";
import { ErrorBox } from "../../ui";
import { HandoffChain } from "../../ui/Handoff";
import { SpecView } from "../../ui/PlanTasks";
import { FileScopeProvider, Prose } from "../../ui/Prose";
import { TaskChanges } from "../../ui/TaskChanges";
import { TaskExecutionOverview } from "./TaskExecutionOverview";
import { TaskVerificationHistory } from "./TaskVerificationHistory";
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
  const current = task ? detail.data?.task_verification?.[task.id] : undefined;
  const evidence = task ? verificationOutcome(task, current) : undefined;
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
          <TaskExecutionOverview task={task} detail={detail.data!} agents={agents} />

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
          <TaskChanges task={task} agents={agents ?? []} transcript={workerTranscript.data} title={(children) => <Section title="改动">{children}</Section>} />
          <Section title="验收">
            {evidence && <p className={`small state ${evidence.tone}`} data-verification={evidence.kind} title={evidence.detail}>{evidence.word}</p>}
            {task.report.forced && <p className="small">{task.report.forced}</p>}
            {task.report.receipt && <p className="muted small">验收提交 <code>{task.report.receipt.sha}</code></p>}
            <TaskVerificationHistory task={task} />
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
