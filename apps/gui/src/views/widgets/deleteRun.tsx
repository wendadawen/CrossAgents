// Deleting a round: a hard delete, so the person sees what goes before it
// does. A run that has not ended is cancelled first. A checkout with work that never landed
// answers 409 with the files; the dialog lists them and offers to go ahead anyway.

import { useState } from "react";
import type { RunDetail } from "@bindings/RunDetail";
import { navigate } from "../../state/router";
import { ACTIVE_RUN } from "../../state/runTree";
import { ApiError, api, errorText } from "../../api";
import { ErrorBox } from "../../ui";
import { agentName } from "../../lib/text";
import { useEscapeKey } from "../../lib/useEscapeKey";
import { useAgents } from "../../state/agents";
import { worksInCheckout } from "../../lib/runMode.ts";
import styles from "../../ui/RunWidgets.module.css";
export function DeleteRunDialog({ detail, onClose }: { detail: RunDetail; onClose: () => void }) {
  const { run } = detail;
  const agents = useAgents();
  const lead = agentName(agents.data, run.planner);
  // Sessions are not the run's: a lead still in the run's checkout is
  // a copy made for it and is archived; the lead itself went home when the run ended.
  const leadAgent = agents.data?.find((a) => a.id === run.planner);
  const copiedLead = !!leadAgent && leadAgent.cwd !== leadAgent.home;
  const live = ACTIVE_RUN.includes(run.status);
  const landed = !!run.landed;
  // A landed run's branches carry nothing the base branch lacks; an unlanded one's carry
  // everything, so they stay unless the person says so.
  const [branches, setBranches] = useState(landed);
  const [cancelled, setCancelled] = useState(false);
  const [files, setFiles] = useState<string[]>([]);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);

  useEscapeKey(!busy, onClose);

  async function remove(force: boolean) {
    setBusy(true);
    setError(undefined);
    try {
      if (live && !cancelled) {
        await api.cancelRun(run.id);
        setCancelled(true);
      }
      await api.deleteRun(run.id, { branches, force });
      const here = window.location.hash.startsWith(`#/work/${run.work_id}`);
      onClose();
      if (here) navigate("");
    } catch (err) {
      setFiles(err instanceof ApiError ? err.files : []);
      setError(errorText(err));
      setBusy(false);
    }
  }

  return (
    <div className="dialog-backdrop" onMouseDown={onClose}>
      <div className="dialog" role="dialog" aria-modal="true" aria-label="删除执行记录" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{live ? "取消并删除本次执行？" : "删除执行记录？"}</h2>
        <p className="setting-hint">
          将删除本次执行的记录、任务与工作目录，保留成员对话与事件日志。
        </p>
        <dl className="kv small">
          <dt>Leader</dt>
          <dd>
            {lead}
            {copiedLead ? (
              <span className="muted"> · 本次执行专用的 Leader 副本，结束后已归档，对话保留且可恢复</span>
            ) : (
              <span className="muted"> · 在工作区里，不受影响</span>
            )}
          </dd>
          <dt>工作区</dt>
          <dd className={`mono ${styles.deleteRepo}`}>
            {run.repo}
          </dd>
          <dt>分支</dt>
          <dd>
            {!worksInCheckout(run) ? (
              <span className="muted">没有单独的分支，直接改在工作目录里</span>
            ) : (
              <>
                <code>{run.branch}</code>
                <span className="muted"> · 基于 </span>
                <code>{run.base_branch}</code>
              </>
            )}
          </dd>
          <dt>落地</dt>
          <dd>
            {landed ? (
              <>
                已落地到 <code>{run.base_branch}</code>
                <span className="muted">（{run.landed!.reference}）</span>
              </>
            ) : !worksInCheckout(run) ? (
              <span className="muted">改动已直接写在工作目录里</span>
            ) : (
              <span className="chip warn" title="改动只在分支上，还没有进 base 分支">
                未落地
              </span>
            )}
          </dd>
        </dl>
        {worksInCheckout(run) && (
          <label className={`row small ${styles.deleteBranchRow}`}>
            <input type="checkbox" checked={branches} disabled={busy} onChange={(e) => setBranches(e.target.checked)} />
            <span>
              同时删除分支 <code>{run.branch}</code>
              {!landed && <span className="muted"> · 未落地的改动会丢失</span>}
            </span>
          </label>
        )}
        {files.length > 0 && (
          <div className="item-warn">
            <div>工作区里还有没提交的改动，删掉就没了：</div>
            <ul className={`small ${styles.deleteFilesList}`}>
              {files.map((file) => (
                <li key={file}>
                  <code>{file}</code>
                </li>
              ))}
            </ul>
          </div>
        )}
        {/* The files say it better than the hub's own sentence; anything else shows as it is. */}
        <ErrorBox error={files.length ? undefined : error} />
        <div className={`row ${styles.deleteActions}`}>
          <button className="ghost" disabled={busy} onClick={onClose}>
            取消
          </button>
          {files.length > 0 ? (
            <button className="danger" disabled={busy} onClick={() => remove(true)}>
              仍然删除
            </button>
          ) : (
            <button className="danger" disabled={busy} onClick={() => remove(false)}>
              {live ? "取消并删除" : "删除"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
