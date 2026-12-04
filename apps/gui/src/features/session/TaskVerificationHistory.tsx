import { useState } from "react";
import type { Task } from "@bindings/Task";
import type { RunTrace } from "@bindings/RunTrace";
import type { CheckResult } from "@bindings/CheckResult";
import type { McpRequestTrace } from "@bindings/McpRequestTrace";
import { request } from "../../lib/apiClient";
import { checkGroupOutcome, commandTraceOutcome, executionOutcome, mcpLifecycleOutcome } from "../../lib/executionOutcome";
import { toolKeyString } from "../../lib/toolcallObservation";
import { when as ago } from "../../lib/time";
import { ErrorBox } from "../../ui";
import { useSharedHubResource } from "../../state/hubCacheStore";
import rw from "../../ui/RunWidgets.module.css";

/** The current check receipts and durable verification history belong to the same task. */
export function TaskVerificationHistory({ task }: { task: Task }) {
  return (
    <>
      {task.report.checks.map((check, i) => <CheckEvidence key={check.execution_id ?? i} check={check} />)}
      <VerificationHistory key={task.id} runId={task.run_id} taskId={task.id} />
    </>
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
