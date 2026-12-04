import { useState } from "react";
import type { Run } from "@bindings/Run";
import { errorText } from "../../lib/apiClient";
import { finishRun, landRun } from "./useRunEnding";
import { firstSentence } from "../../lib/text";
import { full as time, when as ago } from "../../lib/time";
import { Prose } from "../../ui/Prose";
import { ErrorBox } from "../../ui";
import workStyles from "./RunEnding.module.css";
import { awaitsLanding, deliveryTarget, deliveryWord, verificationWord } from "../../lib/runDelivery";


/**
 * The end of a run, with its summary and any pending finish or landing action.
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
  const delivery = run.delivery;
  const target = deliveryTarget(run);
  const landable = awaitsLanding(run);
  const gist = run.summary ? firstSentence(run.summary) : closing
    ? "任务都结束了，等 Leader 合并和写总结"
    : deliveryWord(run);
  const heading = title ?? (closing ? "在收尾" : run.status === "failed" ? "执行失败" : delivery?.state === "pr_opened" ? "已创建 PR" : "做完了");
  const waits = landable || closing;
  const land = landable && (
    <button type="button" className="v3-btn primary" disabled={busy} onClick={() => act(() => landRun(run.id, "merge"))} title={`把 ${run.branch} 合并到 ${target}`}>
      合并到 {target}
    </button>
  );
  return (
    <div className={workStyles.endWrap}>
      <div className={`${workStyles.end} ${waits ? "v3-ask" : workStyles.endQuiet}`} role="status">
        <div className={`q ${workStyles.endQ}`}>
          <b>{heading}</b>
          <span title={run.summary ?? undefined}>{gist}</span>
        </div>
        <button type="button" className="v3-btn" aria-expanded={open} onClick={() => setOpen(!open)}>
          详情
        </button>
        {land}
        {closing && (
          <button type="button" className="v3-btn" disabled={busy} onClick={() => act(() => finishRun(run.id))} title="立即结束任务">
            结束
          </button>
        )}
      </div>
      {open && (
        <div className={workStyles.endDetail}>
          <p>{deliveryWord(run)}{delivery?.reference && <> · {delivery.state === "pr_opened" ? <a href={delivery.reference} target="_blank" rel="noreferrer">{delivery.reference}</a> : <code>{delivery.reference}</code>}</>}
            {run.landed && <span className={workStyles.endBy} title={time(run.landed.at)}>{run.landed.by === "person" ? "你" : run.landed.by}，{ago(run.landed.at)}</span>}
          </p>
          <p>{verificationWord(run)}{delivery?.version && <> · <code title={delivery.version}>{delivery.version.slice(0, 12)}</code></>}
            {delivery?.verification === "stale" && (run.checks_snapshot ?? run.checks_commit) && <span className={workStyles.endBy} title={run.checks_snapshot ?? run.checks_commit ?? undefined}>检查版本 {(run.checks_snapshot ?? run.checks_commit)?.slice(0, 12)}</span>}
          </p>
          {run.summary && <Prose text={run.summary} />}
        </div>
      )}
      <ErrorBox error={error} />
    </div>
  );
}
