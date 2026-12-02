import { useEffect, useState } from "react";
import type { Run } from "@bindings/Run";
import { api, errorText } from "../api";
import { useHubData } from "../hub";
import { firstSentence } from "../lib/text";
import { full as time, when as ago } from "../lib/time";
import { Prose } from "../Prose";
import { RunChanges } from "../review";
import { replaceNavigate } from "../router";
import { NarrowBackButton } from "../shell/BackButton";
import { ErrorBox } from "../ui";
import { useRun } from "./run/useRun";

export { useRun } from "./run/useRun";
export { PlanTasks, SpecView } from "./run/PlanTasks";
export { usePlanApproval } from "./run/usePlanApproval";
export { TaskDetail } from "./run/TaskDetail";

/**
 * An old `#/runs/<id>[/tasks/<task>|/graph|/delete]` link goes to the conversation the run
 * belongs to: its work group's page on this round. A run with no group (one from before work
 * groups) has no page of its own any more; it opens its Leader's conversation.
 */
export function RunRedirect({ runId, tail }: { runId: string; tail: string[] }) {
  const detail = useRun(runId);
  const run = detail.data?.run;
  const rest = tail[0] === "tasks" ? tail.slice(1, 2) : tail.slice(0, 1);
  useEffect(() => {
    if (!run) return;
    if (run.work_id) replaceNavigate("work", run.work_id, run.id, ...rest);
    else replaceNavigate("s", run.planner);
  }, [run?.id, run?.work_id, run?.planner, rest.join("/")]);
  return (
    <>
      <div className="topbar">
        <NarrowBackButton />
        <span className="title">{detail.error ? "加载失败" : "加载中…"}</span>
      </div>
      <div className="page">
        <div className="page-inner">{detail.error && <ErrorBox error={detail.error} />}</div>
      </div>
    </>
  );
}

/**
 * The end of a run: while the lead wraps up (every task ended), or once it is done. A result
 * still to merge waits on the person, so it reads as v3's yellow bar above the composer
 * (可以合并到 main, 查看改动 / 合并); a round that needs nothing more is one quiet line. The
 * summary, where the result landed and the whole diff open under it with 查看改动 / 查看.
 */
export function Ending({
  run,
  closing,
  onDone,
  title,
}: {
  run: Run;
  closing: boolean;
  onDone: () => void;
  /** Replaces 完成 / 收尾中 as the line's title (Work names the round). */
  title?: string;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [open, setOpen] = useState(false);
  async function act(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }
  const landed = run.landed;
  // A run that only answered has nothing to land.
  const diff = useHubData(() => (landed || run.in_place ? Promise.resolve(undefined) : api.runDiff(run.id)), [run.id, !!landed], () => false);
  const empty = !!diff.data && !diff.data.diff.trim();
  const landable = !landed && !run.in_place && !empty;
  // The line's gist: what the lead concluded, else where it ended.
  const gist = run.summary
    ? firstSentence(run.summary)
    : closing
      ? "任务都结束了，等 Leader 合并和写总结"
      : landed
        ? `已经在 ${run.base_branch} 上`
        : run.in_place
          ? "改动已直接写在文件夹里"
          : empty
            ? "没有改动，不用合并"
            : `改动还没合并到 ${run.base_branch}`;
  const heading = title ?? (closing ? "在收尾" : "做完了");
  const waits = landable || closing;
  const land = landable && (
    <button type="button" className="v3-btn primary" disabled={busy} onClick={() => act(() => api.landRun(run.id, "merge"))} title={`把 ${run.branch} 合并到 ${run.base_branch}`}>
      合并到 {run.base_branch}
    </button>
  );
  return (
    <div className="ca-end-wrap">
      <div className={`ca-end ${waits ? "v3-ask" : "quiet"}`} role="status">
        <div className="q">
          <b>{heading}</b>
          <span title={run.summary ?? undefined}>{gist}</span>
        </div>
        <button type="button" className="v3-btn" aria-expanded={open} onClick={() => setOpen(!open)}>
          {landable ? "看改动" : "查看"}
        </button>
        {land}
        {closing && (
          <button type="button" className="v3-btn" disabled={busy} onClick={() => act(() => api.finishRun(run.id))} title="不等 Leader，直接结束这一轮">
            结束
          </button>
        )}
      </div>
      {open && (
        <div className="ca-end-detail">
          {run.in_place ? (
            <p>
              改动已直接写在 <code>{run.repo}</code>
            </p>
          ) : empty ? (
            <p>没有改动，不用合并</p>
          ) : landed ? (
            <p>
              已经在 <code>{run.base_branch}</code> 上：
              {landed.mode === "pr" ? (
                <a href={landed.reference} target="_blank" rel="noreferrer">
                  {landed.reference}
                </a>
              ) : (
                <code>{landed.reference}</code>
              )}
              <span className="ca-end-by" title={time(landed.at)}>
                {landed.by === "person" ? "你" : landed.by}，{ago(landed.at)}
              </span>
            </p>
          ) : (
            <p>
              结果在 <code>{run.branch}</code>，还没进 <code>{run.base_branch}</code>
            </p>
          )}
          {landable && <RunChanges run={run} />}
          {run.summary && <Prose text={run.summary} />}
        </div>
      )}
      <ErrorBox error={error} />
    </div>
  );
}
