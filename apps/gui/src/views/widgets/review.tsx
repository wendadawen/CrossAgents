// A run's total diff before it lands.

import { useMemo, useState } from "react";
import type { Run } from "@bindings/Run";
import { ErrorBox } from "../../ui";
import { ChangeStat, DiffView } from "../../ui/DiffView";
import { useRunChangesDiff } from "../useRunEnding";
import { parseDiff, type DiffFile } from "../../lib/diff";
import rw from "../../ui/RunWidgets.module.css";

/** The files of a diff as a list; a click scrolls to one. */
function FileList({ files, onPick }: { files: DiffFile[]; onPick: (path: string) => void }) {
  return (
    <div className={rw.reviewFiles}>
      {files.map((f) => (
        <button key={f.path} className={rw.reviewFile} onClick={() => onPick(f.path)} title={f.path}>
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
    <details className={rw.runChanges} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary className="small">
        查看全部改动（<code>{run.branch}</code> 对 <code>{run.base_branch}</code>）
      </summary>
      {open && <RunDiff run={run} />}
    </details>
  );
}

function RunDiff({ run }: { run: Run }) {
  const changes = useRunChangesDiff(run.id);
  const files = useMemo(() => (changes.data ? parseDiff(changes.data.diff) : []), [changes.data]);
  const [focus, setFocus] = useState<string>();
  if (changes.error) return <ErrorBox error={changes.error} />;
  if (!changes.data) return <p className="muted small">加载改动…</p>;
  return (
    <div className={rw.review}>
      <div className="small muted">
        {files.length} 个文件 <ChangeStat files={files} />
        {changes.data.truncated && <span className={`chip warn ${rw.truncated}`}>diff 太长，已截断</span>}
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
