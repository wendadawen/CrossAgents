import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { RunTrace } from "@bindings/RunTrace";
import type { CheckResult } from "@bindings/CheckResult";
import type { McpRequestTrace } from "@bindings/McpRequestTrace";
import { useTaskTranscript } from "../../lib/useTaskTranscript";
import { parseHash, replaceNavigate } from "../../state/router";
import { request } from "../../lib/apiClient";
import { checkGroupOutcome, commandTraceOutcome, executionOutcome, mcpLifecycleOutcome, verificationOutcome } from "../../lib/executionOutcome";
import { taskState } from "../../lib/taskState";
import { toolKeyString } from "../../lib/toolcall";
import { agentName, sessionHref } from "../../lib/text";
import { full as time, when as ago } from "../../lib/time";
import { ErrorBox } from "../../ui";
import { StateWord } from "../../ui/StateWord";
import { useSharedHubResource } from "../../state/hubCacheStore";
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
  const current = task ? detail.data?.task_verification?.[task.id] : undefined;
  const evidence = task ? verificationOutcome(task, current) : undefined;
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
            <StateWord state={taskState(task, detail.data?.tasks, undefined, current)} />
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
          <TaskChanges task={task} agents={agents ?? []} transcript={workerTranscript.data} title={(children) => <Section title="改动">{children}</Section>} />
          <Section title="验收">
            {evidence && <p className={`small state ${evidence.tone}`} data-verification={evidence.kind} title={evidence.detail}>{evidence.word}</p>}
            {task.report.forced && <p className="small">{task.report.forced}</p>}
            {task.report.receipt && <p className="muted small">验收提交 <code>{task.report.receipt.sha}</code></p>}
            {task.report.checks.map((check, i) => <CheckEvidence key={check.execution_id ?? i} check={check} />)}
            <VerificationHistory key={task.id} runId={task.run_id} taskId={task.id} />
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

function CheckEvidence({ check }: { check: CheckResult }) {
  const outcome = executionOutcome(check);
  return (
    <details className={rw.checkResult} open={outcome.kind !== "passed"} data-execution-outcome={outcome.kind}>
      <summary title={check.execution_id ?? undefined}>
        <span className={outcome.kind === "passed" ? rw.pass : outcome.tone === "danger" ? rw.fail : "muted"}>{outcome.kind === "passed" ? "✓" : outcome.tone === "danger" ? "✗" : "○"}</span>
        <code>{check.command}</code>
        <span className="small">{outcome.word}</span>
      </summary>
      <p className="muted small">{outcome.detail}</p>
      <pre>{check.output || "（无输出）"}</pre>
    </details>
  );
}

function McpTraceHistory({ requests, lane }: { requests: McpRequestTrace[] | undefined; lane: "task" | "lead" }) {
  if (!requests?.length) return null;
  return (
    <details data-history-mcp-lane={lane}>
      <summary>{lane === "task" ? "本任务 MCP 请求" : "本轮负责人 MCP 请求"}</summary>
      {requests.map((request, i) => {
        const receipt = request.key;
        const identity = receipt ? JSON.stringify([receipt.agent_id, receipt.session_instance_id, receipt.request_id]) : undefined;
        const outcome = mcpLifecycleOutcome(request.lifecycle, "request");
        const execution = request.execution;
        const executed = execution && mcpLifecycleOutcome(execution.lifecycle, "execution");
        return (
          <details key={identity ?? i} className={rw.checkResult} data-mcp-request-id={receipt?.request_id}
            data-history-mcp-request={outcome.kind} data-mcp-caller-disconnected={request.caller_disconnected}>
            <summary title={identity}><code>{request.tool ?? "MCP"}</code> · {outcome.word}{request.caller_disconnected && " · 调用方已断开"}</summary>
            <p className="muted small">{ago(request.at)}{receipt && <> · 请求 ID <code>{receipt.request_id}</code></>}</p>
            {execution && executed ? (
              <div data-history-mcp-execution={executed.kind} data-mcp-execution-id={execution.key.execution_id}
                data-mcp-execution-request-id={execution.key.request.request_id}>
                <p className={`small state ${executed.tone}`}>{executed.word}</p>
                <p className="muted small">执行 ID <code>{execution.key.execution_id}</code> · {ago(execution.completed_at ?? execution.started_at)}</p>
              </div>
            ) : <p className="muted small">无执行收据</p>}
          </details>
        );
      })}
    </details>
  );
}

/** The Hub's event trace survives a retry, worktree cleanup and worker archive. */
function VerificationHistory({ runId, taskId }: { runId: string; taskId: string }) {
  const [open, setOpen] = useState(false);
  const trace = useSharedHubResource<RunTrace>(
    open ? `runTrace:${runId}` : null,
    () => request<RunTrace>("GET", `/v1/runs/${encodeURIComponent(runId)}/trace`),
    event => event.type === "agent.turn_completed" || event.type === "agent.mcp_request" || event.type === "agent.mcp_execution" || event.type === "agent.mcp_caller_disconnected" || ((event.type === "task.command" || event.type === "task.checked") && event.data.run_id === runId),
  );
  const history = trace.data?.tasks.find(task => task.task_id === taskId);
  return (
    <details data-testid="verification-history" onToggle={event => setOpen(event.currentTarget.open)}>
      <summary>验收与命令历史</summary>
      {trace.error && <ErrorBox error={trace.error} />}
      {trace.loading && <p className="muted small">加载中…</p>}
      {trace.data && !history?.checks.length && !history?.lane.commands.length && !history?.lane.mcp_requests.length && !trace.data.lead.mcp_requests.length && <p className="muted small">暂无历史记录</p>}
      {history?.checks.map((attempt, i) => {
        const outcome = checkGroupOutcome(attempt);
        return (
          <details key={i}>
            <summary data-history-check={outcome.kind}>{ago(attempt.at)} · {outcome.word}</summary>
            {attempt.checks.map((check, j) => <CheckEvidence key={check.execution_id ?? j} check={check} />)}
          </details>
        );
      })}
      {history?.lane.commands.map((command, i) => {
        const evidence = command.evidence;
        const outcome = commandTraceOutcome(evidence);
        const identity = evidence.kind === "local_executor" ? evidence.execution_id
          : evidence.kind === "vendor_tool" ? toolKeyString(evidence.key) : undefined;
        return (
          <details key={identity ?? i} className={rw.checkResult} data-history-command={outcome.kind} data-history-command-domain={evidence.kind}>
            <summary title={identity}><code>{command.command}</code> · {outcome.word}</summary>
            <p className="muted small">{outcome.detail} · {ago(command.at)}</p>
            {command.output_tail && <pre>{command.output_tail}</pre>}
          </details>
        );
      })}
      <McpTraceHistory requests={history?.lane.mcp_requests} lane="task" />
      <McpTraceHistory requests={trace.data?.lead.mcp_requests} lane="lead" />
    </details>
  );
}
