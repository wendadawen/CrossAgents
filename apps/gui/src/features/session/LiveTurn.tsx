import { useEffect, useState } from "react";
import { useRateSamples } from "../../state/activity";
import { runHash } from "../../lib/routes";
import { checksPassed, progress, taskState } from "../../lib/taskState";
import { formatRate, tokenRate } from "../../lib/tokenRate";
import { StateWord } from "../../ui/StateWord";
import type { LiveTurn } from "./liveTurnModel";

/** Seconds-resolution time, so a duration counts up while the turn runs. */
function useNow(): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

function useTokenRate(agentId: string | undefined, now: number): string | undefined {
  const samples = useRateSamples(agentId);
  return samples ? formatRate(tokenRate(samples, now)) : undefined;
}

/**
 * What the session's live line under the running turn adds to its own `••• 2m 31s · 运行命令`:
 * the output speed, and the task this session works on for a run with that run's counts.
 */
export function LiveExtras({ agentId, task, run: activeRun, siblings }: Pick<LiveTurn, "agentId" | "task" | "run" | "siblings">) {
  const now = useNow();
  const rate = useTokenRate(agentId, now);
  const run = task && siblings?.length ? progress(siblings) : "";
  const checks = task ? checksPassed(task.report.checks) : "";
  const taskHref = activeRun && task ? runHash(activeRun, task.id) : undefined;
  const runHref = activeRun ? runHash(activeRun) : undefined;
  if (!rate && !task) return null;
  return (
    <>
      {rate && (
        <span className="live-rate" title="最近约 10 秒的输出速度">
          · {rate}
        </span>
      )}
      {task &&
        (taskHref ? (
          <a className="chip live-task" href={taskHref} title={task.title}>
            <code className="bare">#{task.key}</code>
            <StateWord state={taskState(task, siblings)} />
          </a>
        ) : (
          <span className="chip live-task" title={task.title}>
            <code className="bare">#{task.key}</code>
            <StateWord state={taskState(task, siblings)} />
          </span>
        ))}
      {task?.progress && (
        <span className="live-note" title={task.progress}>
          {task.progress}
        </span>
      )}
      {run &&
        (runHref ? (
          <a className="live-run" href={runHref} title="执行进度">
            {run}
          </a>
        ) : (
          <span className="live-run" title="执行进度">
            {run}
          </span>
        ))}
      {checks && <span className="live-checks">{checks}</span>}
    </>
  );
}
