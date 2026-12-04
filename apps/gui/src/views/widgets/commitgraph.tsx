// The commit graph of a run's branches or a session's checkout (lib/graphlayout.ts lays it
// out): one row per commit with its lanes drawn in SVG, branch labels, and, for the commit
// picked, what it changed (against its first parent) below.

import { useEffect, useMemo, useRef, useState } from "react";
import type { GraphRef } from "@bindings/GraphRef";
import { ErrorBox } from "../../ui";
import { when as ago, full as time } from "../../lib/time";
import { ChangeStat, DiffView } from "../../ui/DiffView";
import { openFile } from "../../lib/fileViewer";
import { parseDiff } from "../../lib/diff";
import { layoutGraph, windowOf, type GraphEdge, type GraphRow } from "../../lib/graphlayout";
import { getPlatform } from "../../platform";
import { useCommitDiff, useCommitGraph, type GraphScope } from "./useCommitGraph";
import styles from "./CommitGraph.module.css";

const ROW = 28;
const LANE = 14;
const PAD = 9;
const MID = ROW / 2;
const x = (lane: number) => PAD + lane * LANE;

export function CommitGraphView({ scope, limit = 200 }: { scope: GraphScope; limit?: number }) {
  const graph = useCommitGraph(scope, limit);
  const layout = useMemo(() => (graph.data ? layoutGraph(graph.data) : undefined), [graph.data]);
  const [picked, setPicked] = useState<string>();
  const listRef = useRef<HTMLDivElement>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState({ start: 0, end: 0 });
  // Which rows the legend describes. Measured against the whole panel, never against the
  // list: the legend sits above the list and grows a line when a scrolled-in branch joins it,
  // which shortens the list. Measuring the list would then show fewer rows, drop the branch,
  // shrink the legend, lengthen the list — back and forth forever. It showed up as the panel
  // shaking, full screen only, where the extra height put a row with refs right on the edge.
  // The panel's own height comes from the layout, so the legend cannot move it.
  useEffect(() => {
    const el = listRef.current;
    const box = boxRef.current;
    if (!el || !box) return;
    const update = () => {
      const next = windowOf(el.scrollTop, box.clientHeight, ROW);
      // Same window, same legend: a new object here would re-render for nothing.
      setVisible((now) => (now.start === next.start && now.end === next.end ? now : next));
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(box);
    el.addEventListener("scroll", update);
    return () => { observer.disconnect(); el.removeEventListener("scroll", update); };
  }, [layout, picked]);

  if (graph.error && !graph.data) return <ErrorBox error={graph.error} />;
  if (!graph.data || !layout) return <p className="muted small">加载提交图…</p>;
  if (!layout.rows.length) return <p className="muted small">还没有提交。</p>;
  const width = x(Math.max(layout.lanes, 1) - 1) + PAD;

  return (
    <div className={styles.cgraph} ref={boxRef}>
      <Legend refs={graph.data.refs} colors={layout.colors} rows={layout.rows.slice(visible.start, visible.end)} base={graph.data.base_branch} />
      <div className={styles.list} ref={listRef} role="listbox" aria-label="提交">
        {layout.rows.map((row) => (
          <Row key={row.commit.sha} row={row} width={width} active={picked === row.commit.sha} onPick={() => setPicked(picked === row.commit.sha ? undefined : row.commit.sha)} />
        ))}
        {graph.data.truncated && <div className={`${styles.more} muted small`}>只显示了最近 {layout.rows.length} 个提交，更早的没有列出</div>}
      </div>
      {picked && <CommitDiff key={picked} scope={scope} sha={picked} subject={layout.rows.find((r) => r.commit.sha === picked)?.commit.subject} />}
    </div>
  );
}

/** Which colour is which branch. */
function Legend({ refs, colors, rows, base }: { refs: GraphRef[]; colors: Map<string, number>; rows: GraphRow[]; base?: string | null }) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const visible = new Set(rows.flatMap((row) => row.refs.map((ref) => ref.name)));
  const head = refs.find((ref) => ref.kind === "head");
  const primary = refs.filter((ref) => ref.kind !== "other" || ref.name === base || ref.name === "main" || ref.name === "master" || (!!head && ref.sha === head.sha) || visible.has(ref.name));
  const hidden = refs.filter((ref) => !primary.includes(ref));
  const matches = hidden.filter((ref) => `${ref.name} ${ref.task_title ?? ""}`.toLowerCase().includes(query.toLowerCase()));
  const item = (ref: GraphRef) => (
    <span key={ref.name} className={`${styles.legendItem} ${styles[`gc${colors.get(ref.name) ?? 0}`]}`} title={ref.task_title ? `${ref.name} · ${ref.task_title}` : ref.name}>
      <span className={styles.dot} />{refLabel(ref)} {ref.kind !== "run" && <span className="muted">{KIND_WORD[ref.kind]}</span>}
    </span>
  );
  if (!refs.length) return null;
  return <div className={styles.legendWrap}>
    <div className={`${styles.legend} small`}>{primary.map(item)}</div>
    {hidden.length > 0 && <div className={styles.legendMore}>
      <button className="ghost small" aria-expanded={open} onClick={() => setOpen(!open)}>+{hidden.length} 个分支</button>
      {open && <div className={styles.legendPopover}>
        <input autoFocus={getPlatform().input !== "touch"} aria-label="搜索分支" placeholder="搜索分支" value={query} onChange={(e) => setQuery(e.target.value)} />
        <div className={styles.legendResults}>{matches.map(item)}{!matches.length && <span className="muted small">没有匹配的分支</span>}</div>
      </div>}
    </div>}
  </div>;
}

const KIND_WORD: Record<GraphRef["kind"], string> = { base: "基线", run: "本轮分支", task: "任务", head: "当前", other: "分支" };

function refLabel(ref: GraphRef): string {
  if (ref.kind === "run") return KIND_WORD.run;
  if (ref.kind === "task" && ref.task_key) return `#${ref.task_key}`;
  return ref.name;
}

function Row({ row, width, active, onPick }: { row: GraphRow; width: number; active: boolean; onPick: () => void }) {
  const { commit } = row;
  const cx = x(row.lane);
  return (
    <button className={`${styles.row} ${active ? styles.active : ""} ${row.merge ? styles.merge : ""}`} onClick={onPick} role="option" aria-selected={active} title={`${commit.subject}\n${commit.author} \u00b7 ${time(commit.time)}\n${commit.sha}`}>
      <svg className={styles.lanes} width={width} height={ROW} viewBox={`0 0 ${width} ${ROW}`} aria-hidden>
        {row.top.map((e, i) => (
          <Edge key={`t${i}`} edge={e} y0={0} y1={MID} />
        ))}
        {row.bottom.map((e, i) => (
          <Edge key={`b${i}`} edge={e} y0={MID} y1={ROW} />
        ))}
        {row.merge ? (
          <circle className={`${styles.node} ${styles.merge} ${styles[`gc${color(row.color)}`]}`} cx={cx} cy={MID} r={4.5} />
        ) : (
          <circle className={`${styles.node} ${styles[`gc${color(row.color)}`]}`} cx={cx} cy={MID} r={3.5} />
        )}
      </svg>
      <span className={styles.text}>
        {row.refs.map((ref) => (
          <span key={ref.name} className={`${styles.ref} ${styles[`gc${color(row.color)}`]} ${ref.kind === "run" ? styles.kRun : ref.kind === "head" ? styles.kHead : ""}`} title={ref.task_title ? `${ref.name} · ${ref.task_title}` : ref.name}>
            {refLabel(ref)}
          </span>
        ))}
        {row.refs.length > 1 && <span className={styles.refCount} title={row.refs.map((ref) => ref.name).join(", ")}>+{row.refs.length - 1}</span>}
        {row.merge && <span className={styles.mergeTag}>合并</span>}
        <span className={styles.subject}>{commit.subject || "（无标题）"}</span>
      </span>
      <span className={`${styles.author} muted small`}>{commit.author}</span>
      <span className={`${styles.time} muted small`} title={time(commit.time)}>
        <span className={styles.timeFull}>{ago(commit.time)}</span><span className={styles.timeShort}>{shortTime(commit.time)}</span>
      </span>
      <code className={styles.sha}>{commit.sha.slice(0, 7)}</code>
    </button>
  );
}

function shortTime(value: string): string {
  const date = new Date(value);
  const minutes = Math.max(0, Math.floor((Date.now() - date.getTime()) / 60000));
  if (!Number.isFinite(minutes)) return value;
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h`;
  if (minutes < 10080) return `${Math.floor(minutes / 1440)}d`;
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

const color = (c: number) => (c < 0 ? "x" : String(c));

function Edge({ edge, y0, y1 }: { edge: GraphEdge; y0: number; y1: number }) {
  const x0 = x(edge.from);
  const x1 = x(edge.to);
  const d = x0 === x1 ? `M${x0} ${y0}V${y1}` : `M${x0} ${y0}C${x0} ${(y0 + y1) / 2} ${x1} ${(y0 + y1) / 2} ${x1} ${y1}`;
  return <path className={`${styles.edge} ${styles[`gc${color(edge.color)}`]}`} d={d} />;
}

/** One commit's changes against its first parent; file names open the file. */
function CommitDiff({ scope, sha, subject }: { scope: GraphScope; sha: string; subject?: string }) {
  const changes = useCommitDiff(scope, sha);
  const files = useMemo(() => (changes.data ? parseDiff(changes.data.diff) : []), [changes.data]);
  const fileScope = scope.kind === "run" ? ({ kind: "run", run: scope.run } as const) : ({ kind: "agent", agent: scope.agent } as const);
  return (
    <div className={styles.diff}>
      <div className={`${styles.diffHead} small`}>
        <code>{sha.slice(0, 7)}</code>
        <span className={styles.subject}>{subject}</span>
        {changes.data && (
          <span className="muted">
            {files.length} 个文件 <ChangeStat files={files} />
          </span>
        )}
        {changes.data?.truncated && <span className="chip warn">diff 太长，已截断</span>}
      </div>
      {changes.error && <ErrorBox error={changes.error} />}
      {!changes.data && !changes.error && <p className="muted small">加载改动…</p>}
      {changes.data && (files.length ? <DiffView files={files} onOpenFile={(path) => openFile({ scope: fileScope, path })} /> : <p className="muted small">这个提交没有改文件。</p>)}
    </div>
  );
}
