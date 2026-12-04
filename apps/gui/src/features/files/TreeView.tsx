import type { CSSProperties, ReactNode } from "react";
import { ChevronDown, ChevronRight, File, Folder, FolderOpen, Search, X } from "lucide-react";
import { baseOf, changeMark, dirOf, type ChangeMark } from "../../lib/files";
import fs from "./Files.module.css";
import type { DirState } from "./model";

export const EMPTY_MARKS: ChangeMark = { files: new Map(), dirs: new Set() };

export function FilesTree({
  workspaceName,
  root,
  showAll,
  onShowAll,
  refresh,
  collapseButton,
  dirs,
  open,
  selected,
  onToggle,
  onPick,
  marks,
  query,
  onQuery,
  results,
  truncated,
  searching,
  searchError,
}: {
  workspaceName: string;
  root: string;
  showAll: boolean;
  onShowAll: (update: (v: boolean) => boolean) => void;
  refresh: ReactNode;
  collapseButton?: ReactNode;
  dirs: Map<string, DirState>;
  open: Set<string>;
  selected: string | null;
  onToggle: (dir: string) => void;
  onPick: (path: string) => void;
  marks: ChangeMark;
  query: string;
  onQuery: (value: string) => void;
  results: string[] | null;
  truncated: boolean;
  searching: boolean;
  searchError?: string;
}) {
  const filtered = !!query.trim();
  return (
    <div className={fs.fpTreePane}>
      <div className={fs.fvTreeHead}>
        <span className={fs.fpRoot} title={root || undefined} data-testid="file-tree-root">
          {workspaceName}
        </span>
        <span className="spacer" />
        <div className={fs.fvIgnored} title="显示被 .gitignore 忽略的文件">
          <span>忽略的文件</span>
          <button
            className={`toggle ${showAll ? "on" : ""}`}
            role="switch"
            aria-checked={showAll}
            aria-label="显示被 .gitignore 忽略的文件"
            onClick={() => onShowAll((v) => !v)}
          >
            <span />
          </button>
        </div>
        {refresh}
        {collapseButton}
      </div>
      <div className={fs.fpFilter}>
        <Search size={13} />
        <input
          value={query}
          onChange={(e) => onQuery(e.target.value)}
          placeholder="过滤整个工作区…"
          aria-label="过滤文件"
          spellCheck={false}
        />
        {query && (
          <button className="ghost icon" onClick={() => onQuery("")} title="清除过滤" aria-label="清除过滤">
            <X size={12} />
          </button>
        )}
      </div>
      <div className={fs.fvTreeScroll}>
        {filtered ? (
          <SearchResults
            paths={results ?? []}
            searching={searching}
            error={searchError}
            truncated={truncated}
            selected={selected}
            marks={marks}
            onPick={onPick}
          />
        ) : (
          <TreeLevel
            dir=""
            depth={0}
            dirs={dirs}
            open={open}
            selected={selected}
            onToggle={onToggle}
            onPick={onPick}
            marks={marks}
          />
        )}
      </div>
    </div>
  );
}

function SearchResults({
  paths,
  searching,
  error,
  truncated,
  selected,
  marks,
  onPick,
}: {
  paths: string[];
  searching: boolean;
  error?: string;
  truncated: boolean;
  selected: string | null;
  marks: ChangeMark;
  onPick: (path: string) => void;
}) {
  if (searching && !paths.length) return <div className={fs.fvTreeNote}>搜索中…</div>;
  if (error) return <div className={`${fs.fvTreeNote} ${fs.err}`}>{error}</div>;
  if (!paths.length) return <div className={fs.fvTreeNote}>没有匹配的文件。</div>;
  return (
    <>
      {paths.map((path) => {
        const change = marks.files.get(path);
        const dir = dirOf(path);
        return (
          <button
            key={path}
            className={`fv-node ${fs.searchHit} ${selected === path ? "sel" : ""}`}
            onClick={() => onPick(path)}
            title={path}
          >
            <span className="chev" />
            <File size={14} className="ico" />
            <span className={fs.fpHitDir}>{dir ? `${dir}/` : ""}</span>
            <span className={`name ${change ? `changed ${change}` : ""}`}>{baseOf(path)}</span>
            {change && (
              <span className={`${fs.fvBadge} ${fs[change] ?? ""}`} title={change}>
                {changeMark(change)}
              </span>
            )}
          </button>
        );
      })}
      {truncated && <div className={fs.fvTreeNote}>结果太多，只显示前 200 个。</div>}
    </>
  );
}

export function TreeLevel(props: {
  dir: string;
  depth: number;
  dirs: Map<string, DirState>;
  open: Set<string>;
  selected: string | null;
  onToggle: (dir: string) => void;
  onPick: (path: string) => void;
  marks: ChangeMark;
}) {
  const { dir, depth, dirs, open, selected, onToggle, onPick, marks } = props;
  const entries = dirs.get(dir);
  const pad: CSSProperties = { paddingLeft: 8 + depth * 14 };
  if (!entries || entries === "loading") {
    return (
      <div className={fs.fvTreeNote} style={pad}>
        加载中…
      </div>
    );
  }
  if ("error" in entries) {
    return (
      <div className={`${fs.fvTreeNote} ${fs.err}`} style={pad}>
        {entries.error}
      </div>
    );
  }
  if (entries.length === 0 && depth > 0) {
    return (
      <div className={fs.fvTreeNote} style={pad}>
        （空）
      </div>
    );
  }
  return (
    <>
      {entries.map((e) => {
        const isDir = e.kind === "dir";
        const isOpen = isDir && open.has(e.path);
        const change = isDir ? undefined : marks.files.get(e.path);
        const changedDir = isDir && marks.dirs.has(e.path);
        return (
          <div key={e.path}>
            <button
              className={`fv-node ${selected === e.path ? "sel" : ""} ${e.ignored ? "ignored" : ""}`}
              style={pad}
              onClick={() => (isDir ? onToggle(e.path) : onPick(e.path))}
              title={e.ignored ? `${e.path}（被 .gitignore 忽略）` : e.path}
            >
              <span className="chev">
                {isDir ? isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} /> : null}
              </span>
              {isDir ? (
                isOpen ? <FolderOpen size={14} className="ico dir" /> : <Folder size={14} className="ico dir" />
              ) : (
                <File size={14} className="ico" />
              )}
              <span className={`name ${change ? `changed ${change}` : ""}`}>{e.name}</span>
              {changedDir && (
                <span className={fs.fvDot} title="这个文件夹里有未提交的改动" aria-label="这个文件夹里有未提交的改动" />
              )}
              {change && (
                <span className={`${fs.fvBadge} ${fs[change] ?? ""}`} title={change}>
                  {changeMark(change)}
                </span>
              )}
            </button>
            {isOpen && <TreeLevel {...props} dir={e.path} depth={depth + 1} />}
          </div>
        );
      })}
    </>
  );
}
