import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Run } from "@bindings/Run";
import { errorText } from "../../lib/apiClient";
import { runHash } from "../../lib/routes";
import { refusedTasks } from "../../lib/unusable";
import { ErrorBox } from "../../ui";
import { usePlanApproval } from "../../lib/usePlanApproval";
import { usePlatform } from "../../platform";
import { PlanTasks } from "../../ui/PlanTasks";
import { StateWord } from "../../ui/StateWord";
import { renderTaskApprovalRow } from "../../ui/TaskRowPicks";
import styles from "./PlanDock.module.css";
import sessionStyles from "./Session.module.css";

/**
 * A plan waiting for approval, docked where the composer is (the draft is kept). Keys: 1
 * approve, 2 reject with a reason, 3 or Esc reply to the planner first.
 */
export function PlanDock({ run, onDone, onReply, placement = "composer" }: { run: Run; onDone: () => void; onReply: () => void; placement?: "composer" | "context" }) {
  const [rejecting, setRejecting] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const ref = useRef<HTMLDivElement>(null);
  const touch = usePlatform().input === "touch";
  const choices = usePlanApproval(run, busy);

  useEffect(() => {
    if (!touch && placement === "composer") ref.current?.focus();
  }, [touch, placement]);

  async function act(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      onDone();
    } catch (err) {
      // A task the hub will not hand out says why on its own row (usePlanApproval refuses);
      // anything else is about the run as a whole.
      const text = errorText(err);
      if (!Object.keys(refusedTasks(text, run.plan.map((t) => t.key))).length) setError(text);
    } finally {
      setBusy(false);
    }
  }
  const approve = () => choices.ready && act(choices.approve);

  function onKey(e: KeyboardEvent<HTMLDivElement>) {
    if (rejecting || busy) return;
    const target = e.target instanceof Element ? e.target : null;
    if (target?.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])')) return;
    if (e.key === "1") approve();
    else if (e.key === "2") setRejecting(true);
    else if (e.key === "3" || e.key === "Escape") onReply();
    else return;
    e.preventDefault();
  }

  return (
    <div className={placement === "composer" ? sessionStyles.composerWrap : styles.contextPlan}>
      <div className={styles.planDock} tabIndex={-1} ref={ref} onKeyDown={onKey} role={placement === "composer" ? "dialog" : "region"} aria-label="计划待批准">
        <header>
          <StateWord state={{ glyph: "○", word: "计划待批准", tone: "warn", bucket: "needs_you", live: false }} />
          <span className="muted small">{run.plan.length} 个任务</span>
          <span className="spacer" />
          {placement === "composer" && <a className="small" href={runHash(run)}>{run.title}</a>}
        </header>
        <div className={styles.planDockBody}>
          <PlanTasks run={run} agents={choices.agents} pick={(task) => renderTaskApprovalRow(choices.rowProps(task))} />
          {run.note && <div className={`small muted ${styles.planDockNote}`}>上次驳回：{run.note}</div>}
        </div>
        <footer>
          {rejecting ? (
            <>
              <textarea rows={2} autoFocus={!touch} placeholder="驳回理由（必填），会转给 Leader" value={reason} onChange={(e) => setReason(e.target.value)} />
              <button className="danger" disabled={busy || !reason.trim()} onClick={() => act(() => choices.reject(reason.trim()))}>
                驳回
              </button>
              <button className="ghost" onClick={() => setRejecting(false)}>
                取消
              </button>
            </>
          ) : (
            <>
              <button className="primary" disabled={busy || !choices.ready} onClick={approve}>
                <kbd>1</kbd> 批准并开工
              </button>
              <button disabled={busy} onClick={() => setRejecting(true)}>
                <kbd>2</kbd> 驳回并说明
              </button>
              <button className="ghost" onClick={onReply}>
                <kbd>3</kbd> 先回复 Leader
              </button>
            </>
          )}
        </footer>
        {error && <ErrorBox error={error} />}
      </div>
    </div>
  );
}
