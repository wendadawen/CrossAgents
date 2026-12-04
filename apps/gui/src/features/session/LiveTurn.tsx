import type { TranscriptItem } from "@bindings/TranscriptItem";
import { toolKeyString } from "../../lib/toolcallObservation";
import { useClockTick } from "../../lib/clock";
import { usePulse, useRateSamples } from "../../state/activity";
import { runHash } from "../../lib/routes";
import { checksPassed, progress, taskState } from "../../lib/taskState";
import { verificationOutcome } from "../../lib/executionOutcome";
import { formatRate, tokenRate } from "../../lib/tokenRate";
import { QUIET_AFTER, duration, liveActivity, liveNow, quietSeconds } from "../../lib/workLive";
import { StateWord } from "../../ui/StateWord";
import { quietBaseline, type LiveTurn } from "./liveTurnModel";
import { useLiveLineContexts } from "./sessionContext";
import styles from "./Session.module.css";

function useTokenRate(agentId: string | undefined, now: number): string | undefined {
  const samples = useRateSamples(agentId);
  return samples ? formatRate(tokenRate(samples, now)) : undefined;
}

/**
 * What the session's live line under the running turn adds to its own `••• 2m 31s · 运行命令`:
 * the output speed, and the task this session works on for a run with that run's counts.
 */
export function LiveExtras({ agentId, task, run: activeRun, siblings, taskActivity, taskVerification }: Pick<LiveTurn, "agentId" | "task" | "run" | "siblings" | "taskActivity" | "taskVerification">) {
  const now = useClockTick();
  const rate = useTokenRate(agentId, now);
  const run = task && siblings?.length ? progress(siblings, taskActivity) : "";
  const checks = task && (task.report.checks.length || task.report.receipt || task.report.unchecked || task.report.forced || task.report.interrupted || task.report.verified_sha || task.report.failure) ? verificationOutcome(task, taskVerification) : undefined;
  const taskHref = activeRun && task ? runHash(activeRun, task.id) : undefined;
  const runHref = activeRun ? runHash(activeRun) : undefined;
  if (!rate && !task) return null;
  return (
    <>
      {rate && (
        <span className={styles.liveRate} title="最近约 10 秒的输出速度">
          · {rate}
        </span>
      )}
      {task &&
        (taskHref ? (
          <a className={`chip ${styles.liveTask}`} href={taskHref} title={task.title}>
            <code className="bare">#{task.key}</code>
            <StateWord state={taskState(task, siblings, taskActivity?.[task.id], taskVerification)} />
          </a>
        ) : (
          <span className={`chip ${styles.liveTask}`} title={task.title}>
            <code className="bare">#{task.key}</code>
            <StateWord state={taskState(task, siblings, taskActivity?.[task.id], taskVerification)} />
          </span>
        ))}
      {task?.progress && (
        <span className={styles.liveNote} title={task.progress}>
          {task.progress}
        </span>
      )}
      {run &&
        (runHref ? (
          <a className={styles.liveRun} href={runHref} title="执行进度">
            {run}
          </a>
        ) : (
          <span className={styles.liveRun} title="执行进度">
            {run}
          </span>
        ))}
      {checks && <span className={styles.liveChecks} title={checks.detail}>{checks.kind === "passed" && task ? checksPassed(task.report.checks) : checks.word}</span>}
    </>
  );
}

/**
 * The bottom of a running turn using server-authored `last_output_at` (with `started_at` / pulse fallback)
 * so switching conversations never resets the elapsed quiet timer.
 */
export function LiveLine({
  agentId,
  since,
  lastOutputAt,
  items,
}: {
  agentId: string;
  since: string;
  lastOutputAt?: string;
  items: TranscriptItem[];
}) {
  const { cwd, info, shown } = useLiveLineContexts();
  const now = useClockTick();
  const pulse = usePulse(agentId);
  const seenAt = quietBaseline({ lastOutputAt, since, pulseAt: pulse?.at });
  const last = items[items.length - 1];
  const onScreen = last?.type === "tool_call" && last.key && shown.id === toolKeyString(last.key);
  const current = onScreen ? undefined : liveNow(items, cwd);
  const quiet = seenAt !== undefined ? quietSeconds(seenAt, now) : 0;
  return (
    <div className={`working ${styles.liveTurn}`}>
      <div className={`working-row ${styles.workingRow}`}>
        <span className={`${styles.busyDots} ${quiet >= QUIET_AFTER ? styles.busyDotsStill : ""}`.trim()} aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
        <span className="muted small">{duration(now - new Date(since).getTime())}</span>
        <span>· {liveActivity(items)}</span>
        {info && <LiveExtras agentId={info.agentId} task={info.task} siblings={info.siblings} taskActivity={info.taskActivity} taskVerification={info.taskVerification} run={info.run} />}
      </div>
      {current && (
        <div className="working-now" title={current.title}>
          {current.title}
        </div>
      )}
      {current?.output && (
        <pre
          className="working-out"
          aria-label="最新输出"
          title={current.output.hidden ? `前面还有 ${current.output.hidden} 行` : undefined}
        >
          {current.output.lines.join("\n")}
        </pre>
      )}
      {quiet >= QUIET_AFTER && <div className="muted small">已 {quiet} 秒没有新输出</div>}
    </div>
  );
}
