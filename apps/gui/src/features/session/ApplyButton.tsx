import styles from "./Apply.module.css";
import type { Run } from "@bindings/Run";
import { executionOutcome } from "../../lib/executionOutcome";
import { useFeatureSupport } from "../../lib/features";
import { useArmed } from "../../lib/useArmed";
import { useApplyRun } from "./useApplyRun";

export function ApplyButton({ run }: { run: Run }) {
  // A hub without apply, and one that refused it (403) greys the button with its
  // own message instead of raising an error.
  const gate = useFeatureSupport("apply");
  const eligible = run.mode?.lead === "in_place" && run.mode?.vcs === "git";
  const { status, report, error, busy, apply } = useApplyRun(run, eligible);
  const confirmApply = useArmed();
  if (!eligible || !gate.show) return null;
  const pending = status?.outcome === "ok" && status.integration !== status.applied && status.integration !== status.snapshot;
  if (status && !pending && !report && !error && !gate.disabled) return null;
  const reason = gate.disabled ? gate.reason : error || (!status ? "正在读取集成状态" : !pending ? "没有待应用的结果" : "");
  return (
    <div className={styles.control}>
      <button
        className={confirmApply.armed ? "danger small" : "ghost small"}
        disabled={busy || !pending || gate.disabled}
        title={reason || (confirmApply.armed ? "再次点击以确认应用" : "将 Worker 结果应用到原目录")}
        aria-disabled={gate.disabled || undefined}
        onClick={() => confirmApply.click(() => void apply())}
      >
        {confirmApply.armed ? "确认应用到原目录？" : "应用到原目录"}
      </button>
      {reason && !report && <span className="muted">{reason}</span>}
      {(report || error) && (
        <div role="status" className={styles.report}>
          {error && <p>{error}</p>}
          {report && (
            <>
              <strong>应用结果：{report.outcome}</strong>
              {report.reason && <p>{report.reason}</p>}
              {report.detail && <pre>{report.detail}</pre>}
              {!!report.files?.length && <p>文件：{report.files.join("、")}</p>}
              {report.note && <p>{report.note}</p>}
              {report.rerun && (
                <>
                  <p>原目录复跑检查：</p>
                  {report.rerun.error && <p>{report.rerun.error}</p>}
                  {report.rerun.results.length === 0 && !report.rerun.error && <p>没有匹配的检查</p>}
                  {report.rerun.results.map((r, i) => {
                    const outcome = executionOutcome(r);
                    return (
                      <div key={r.execution_id ?? i} title={r.execution_id ?? undefined}>
                        <strong>{outcome.word}：{r.command}</strong>
                        <p>{outcome.detail}</p>
                        <pre>{r.output}</pre>
                      </div>
                    );
                  })}
                </>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}
