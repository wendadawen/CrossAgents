// A session's running turn, where its conversation is not: the session header and the sidebar
// row. The three facts are the same ones the live line under the turn
// shows — how long this turn has run, what it does now, and how long since it last moved — from
// the same pure functions (lib/workGroups.ts `liveProgress`), so the places never disagree.
//
// Nothing here invents a progress figure: a turn without a known step count says what it is
// doing, and only a task's own counts (its run's tasks, its acceptance checks) are shown.

import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { noteTurn, pulseKnown, usePulse, useRateSamples } from "../../state/activity";
import { api } from "../../api";
import { runHash } from "../../lib/routes";
import { turnsOf } from "../../lib/transcriptFold";
import { StateWord } from "./parts";
import { checksPassed, progress, taskState } from "../../lib/taskState";
import { formatRate, tokenRate } from "../../lib/tokenRate";
import { liveProgress } from "../../lib/workGroups";

/** Seconds-resolution time, so a duration counts up while the turn runs. */
function useNow(): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

function parseTs(value: string | number | null | undefined): number | undefined {
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (typeof value === "string" && value) {
    const parsed = Date.parse(value);
    return Number.isFinite(parsed) ? parsed : undefined;
  }
  return undefined;
}

/**
 * Server-authored quiet baseline timestamp: `last_output_at ?? started_at`, falling back to
 * module-level `pulses` in `activity.ts` only when absent (never component-local `Date.now()`).
 */
export function quietBaseline({
  lastOutputAt,
  since,
  pulseAt,
}: {
  lastOutputAt?: string | number | null;
  since?: string | number | null;
  pulseAt?: number;
}): number | undefined {
  return parseTs(lastOutputAt) ?? parseTs(since) ?? (pulseAt !== undefined && Number.isFinite(pulseAt) ? pulseAt : undefined);
}

/** Derives the quiet baseline from `last_output_at ?? started_at`, falling back to `pulses` only if absent. */
function useSeen(agentId: string | undefined, since?: number | string | null, lastOutputAt?: number | string | null): number | undefined {
  const pulse = usePulse(agentId ?? "");
  return quietBaseline({ lastOutputAt, since, pulseAt: agentId ? pulse?.at : undefined });
}

/**
 * How fast the running turn writes, `42 tok/s`, over the last ~10 seconds of the agent's
 * `agent.usage` counts. Nothing at all when it is not known (a driver without token counts, a
 * turn just started) or nothing came out lately: the pulsing dot beside it still says it runs.
 */
function useTokenRate(agentId: string | undefined, now: number): string | undefined {
  const samples = useRateSamples(agentId);
  return samples ? formatRate(tokenRate(samples, now)) : undefined;
}

export type LiveTurn = {
  /** The session, whose output speed the line shows when its driver reports tokens. */
  agentId?: string;
  /** The turn's start, ms. */
  since: number;
  /** When the turn last produced output or tool activity, ms. */
  lastOutputAt?: number;
  items: TranscriptItem[];
  /** The task this session works on for a run now, and the run's tasks for its progress. */
  task?: Task;
  run?: Run;
  siblings?: Task[];
};

/**
 * The session header's line: `••• 2m 31s · 运行命令 · #p1 运行中 · 3/5 已合并 · 2/3 检查通过`.
 * A quiet turn says how long in place of nothing else, in warning colour.
 */
export function TurnLive({ agentId, since, lastOutputAt, items, task, run: activeRun, siblings }: LiveTurn) {
  const now = useNow();
  const at = useSeen(agentId, since, lastOutputAt);
  const rate = useTokenRate(agentId, now);
  const p = liveProgress(items, { since, at, now });
  const run = task && siblings?.length ? progress(siblings) : "";
  const checks = task ? checksPassed(task.report.checks) : "";
  const taskHref = activeRun && task ? runHash(activeRun, task.id) : undefined;
  const runHref = activeRun ? runHash(activeRun) : undefined;
  const line = [p.elapsed && `已跑 ${p.elapsed}`, rate, p.activity, task && `#${task.key}`, task?.progress, run, checks, p.quietText].filter(Boolean).join(" · ");
  return (
    <div className={`live-bar ${p.quietText ? "quiet" : ""}`} role="group" aria-label="本轮进度" title={line}>
      <span className="busy-dots" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      {p.elapsed && <span className="live-elapsed">{p.elapsed}</span>}
      {rate && (
        <span className="live-rate" title="最近约 10 秒的输出速度">
          {rate}
        </span>
      )}
      <span className="live-what">{p.activity}</span>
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
      {p.quietText && <span className="live-quiet">{p.quietText}</span>}
    </div>
  );
}

/**
 * What the session's live line under the running turn adds to its own `••• 2m 31s · 运行命令`:
 * the output speed, and the task this session works on for a run with that run's counts — the
 * facts the header once repeated in a bar of its own, now said once, where the turn is.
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

/**
 * A sidebar row's suffix: `2m 31s · 运行命令`, or, once quiet, just `5 分钟没动静` — the number
 * worth noticing when someone wonders whether a session is stuck. The title carries all three.
 */
export function RowLive({ since, at, items }: { since?: number; at?: number; items: TranscriptItem[] }) {
  const now = useNow();
  const p = liveProgress(items, { since, at: at ?? now, now });
  const text = p.quietText ?? [p.elapsed, p.activity].filter(Boolean).join(" · ");
  const full = [p.elapsed, p.activity, p.quietText].filter(Boolean).join(" · ");
  return (
    <span className={`row-live ${p.quietText ? "quiet" : ""}`} title={full}>
      {text}
    </span>
  );
}

/**
 * The end of a sidebar row's first line: how long the turn has run, or how long it has been
 * quiet; beside the pulsing dot, how fast it writes when that is known (`42 tok/s`).
 */
export function RowElapsed({ agentId, since, at, items }: { agentId?: string; since?: number; at?: number; items: TranscriptItem[] }) {
  const now = useNow();
  const rate = useTokenRate(agentId, now);
  const p = liveProgress(items, { since, at: at ?? now, now });
  return (
    <span className={`member-elapsed ${p.quietText ? "quiet" : ""}`} title={[p.elapsed, rate, p.activity, p.quietText].filter(Boolean).join(" · ")}>
      <i className="working-dot" />
      {/* Time first in the markup, drawn right to left: a row short of room wraps the speed out
          of sight and keeps the time (sidebar.css). */}
      <span className="member-elapsed-facts">
        <span className="member-elapsed-time">{p.quietText ?? p.elapsed}</span>
        {rate && !p.quietText && <span className="member-rate">{rate}</span>}
      </span>
    </span>
  );
}

/**
 * The row of an agent whose status says it is running, with the facts its pulse has. Undefined
 * while there is nothing live to show (the turn ended, or this page has not seen it yet).
 */
export function useRowLive(agent: Agent): { since?: number; at?: number; items: TranscriptItem[] } | undefined {
  const pulse = usePulse(agent.id);
  if (agent.status !== "running" || !pulse || pulse.over) return undefined;
  return pulse;
}

/** Agents already asked for their transcript: one request per running turn, not per render. */
const asked = new Set<string>();

/**
 * A running turn that began before the page loaded has no start in the event stream. Its
 * transcript does, so ask for it once: the row then shows the real elapsed time instead of
 * nothing. A failed request is not retried while that turn keeps running; the next turn is
 * asked about again.
 */
export function usePulseSeeds(agents: Agent[]) {
  const running = agents.filter((a) => a.status === "running" && !pulseKnown(a.id));
  const key = running.map((a) => a.id).join("|");
  useEffect(() => {
    // A session that is no longer running may run again later: let that turn be asked about too.
    for (const agent of agents) if (agent.status !== "running") asked.delete(agent.id);
    for (const agent of running) {
      if (asked.has(agent.id)) continue;
      asked.add(agent.id);
      // The running turn is among the last ones: a long conversation is not fetched whole for it.
      api.transcript(agent.id, { limit: 20 }).then(
        (t) => {
          const turn = turnsOf(t).findLast((x) => x.started_at && !x.completed_at);
          if (turn?.started_at) {
            const lastAt = turn.last_output_at ? Date.parse(turn.last_output_at) : undefined;
            noteTurn(agent.id, Date.parse(turn.started_at), turn.items, lastAt);
          }
        },
        () => {},
      );
    }
    // Only the set of running ids matters; `running` and `agents` are rebuilt every render.
  }, [key]);
}
