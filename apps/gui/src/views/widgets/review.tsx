// A run's total diff before it lands.

import { useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import { api } from "../../api";
import { ErrorBox } from "../../ui";
import { ChangeStat, DiffView } from "../../ui/DiffView";
import { useHubData } from "../../state/hub";
import { parseDiff, type DiffFile } from "../../lib/diff";

/** The files of a diff as a list; a click scrolls to one. */
function FileList({ files, onPick }: { files: DiffFile[]; onPick: (path: string) => void }) {
  return (
    <div className="review-files">
      {files.map((f) => (
        <button key={f.path} className="review-file" onClick={() => onPick(f.path)} title={f.path}>
          <span className="mono">{f.path}</span>
          <ChangeStat files={[f]} />
        </button>
      ))}
    </div>
  );
}

/** The run branch against its base: what landing brings in. Loaded when opened. */
export function RunChanges({ run }: { run: Run }) {
  const [open, setOpen] = useState(false);
  return (
    <details className="run-changes" onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary className="small">
        查看全部改动（<code>{run.branch}</code> 对 <code>{run.base_branch}</code>）
      </summary>
      {open && <RunDiff run={run} />}
    </details>
  );
}

function RunDiff({ run }: { run: Run }) {
  const changes = useHubData(() => api.runDiff(run.id), [run.id], (e) => e.type === "task.status_changed" && e.data.run_id === run.id);
  const files = useMemo(() => (changes.data ? parseDiff(changes.data.diff) : []), [changes.data]);
  const [focus, setFocus] = useState<string>();
  if (changes.error) return <ErrorBox error={changes.error} />;
  if (!changes.data) return <p className="muted small">加载改动…</p>;
  return (
    <div className="review">
      <div className="small muted">
        {files.length} 个文件 <ChangeStat files={files} />
        {changes.data.truncated && <span className="chip warn" style={{ marginLeft: 6 }}>diff 太长，已截断</span>}
      </div>
      {files.length === 0 ? (
        <p className="muted small">当前分支暂无已合并改动。</p>
      ) : (
        <>
          <FileList files={files} onPick={setFocus} />
          <DiffView files={files} focus={focus} />
        </>
      )}
    </div>
  );
}
