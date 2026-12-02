import { useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { PanelRightClose, PanelRightOpen, RefreshCw } from "lucide-react";
import type { FileStatusEntry } from "@bindings/FileStatusEntry";
import { api, errorText, scopeKey, scopePath } from "../../api";
import { useResolved } from "../../fileResolve";
import { changeIndex, outlineOf } from "../../lib/files";
import { langOf } from "../../lib/highlight";
import { usePlatform } from "../../platform";
import "../../files.css";
import styles from "./FilesPane.module.css";
import { CodePreview } from "./CodePreview";
import { FileCrumbs, FileTabs } from "./FilesPaneHeader";
import {
  addTab,
  closeTabState,
  loadedOf,
  parentDirs,
  type DirState,
  type FileScope,
  type FileState,
} from "./model";
import { openFile, openHtmlOrFallback, useCopyNotice } from "./store";
import { FilesTree } from "./TreeView";

/** Below this width the tree and the file take turns; above it they stand side by side. */
const WIDE_PANE = 660;
const TREE_WIDTH_KEY = "crossagents.files.treeWidth";
const TREE_COLLAPSED_KEY = "crossagents.files.treeCollapsed";
const TREE_MIN = 160;
const TREE_MAX = 480;

function readTreeWidth(): number | null {
  try {
    const n = Number(localStorage.getItem(TREE_WIDTH_KEY));
    return Number.isFinite(n) && n >= TREE_MIN && n <= TREE_MAX ? n : null;
  } catch {
    return null;
  }
}

function writeTreeWidth(value: number | null) {
  try {
    if (value === null) localStorage.removeItem(TREE_WIDTH_KEY);
    else localStorage.setItem(TREE_WIDTH_KEY, String(Math.round(value)));
  } catch {
    // Ignore storage failures.
  }
}

function readTreeCollapsed(): boolean {
  try {
    return localStorage.getItem(TREE_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

/** What the 文件 pane had open for a scope: switching dock tabs or conversations unmounts it. */
type PaneSaved = { tabs: string[]; active: string | null; open: Set<string>; showAll: boolean };
const remembered = new Map<string, PaneSaved>();

/** The pane's own browser: tabs of files, one tree, a workspace-wide name filter and git marks. */
function usePaneBrowser(scope: FileScope, saved?: PaneSaved) {
  const key = scopeKey(scope);
  const [showAll, setShowAll] = useState(saved?.showAll ?? true);
  const [dirs, setDirs] = useState<Map<string, DirState>>(new Map());
  const [open, setOpen] = useState<Set<string>>(saved?.open ?? new Set([""]));
  const [root, setRoot] = useState("");
  const [tabs, setTabs] = useState<string[]>(() =>
    saved ? [...new Set([...saved.tabs, ...(saved.active ? [saved.active] : [])])] : [],
  );
  const [active, setActive] = useState<string | null>(saved?.active ?? null);
  const [line, setLine] = useState<number | undefined>(undefined);
  const [file, setFile] = useState<FileState>(null);
  const [reloads, setReloads] = useState(0);
  const [status, setStatus] = useState<FileStatusEntry[]>([]);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<string[] | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string>();

  const loadDir = (dir: string, all = showAll) => {
    setDirs((map) => new Map(map).set(dir, map.get(dir) && map.get(dir) !== "loading" ? map.get(dir)! : "loading"));
    api.filesTree(scope, dir, all).then(
      (r) => {
        if (dir === "") setRoot(r.root);
        setDirs((map) => new Map(map).set(dir, r.entries));
      },
      (e) => setDirs((map) => new Map(map).set(dir, { error: errorText(e) })),
    );
  };

  // The tree's root, and everything again when ignored files are shown or hidden.
  useEffect(() => {
    setDirs(new Map());
    for (const dir of open) loadDir(dir, showAll);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showAll, reloads]);

  // The working copy's marks; a non-git directory simply has none.
  useEffect(() => {
    let live = true;
    api.filesStatus(scope).then(
      (r) => live && setStatus(r.git ? r.entries : []),
      () => live && setStatus([]),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, reloads]);

  // The active file.
  useEffect(() => {
    if (!active) {
      setFile(null);
      return;
    }
    let live = true;
    setFile("loading");
    api.filesContent(scope, active).then(
      (r) => live && setFile(r),
      (e) => live && setFile({ error: errorText(e) }),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, reloads]);

  // Names across the whole workspace, debounced while typing.
  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setResults(null);
      setTruncated(false);
      setSearchError(undefined);
      setSearching(false);
      return;
    }
    let live = true;
    setSearching(true);
    const timer = setTimeout(() => {
      api.filesSearch(scope, q, showAll).then(
        (r) => {
          if (!live) return;
          setResults(r.paths);
          setTruncated(r.truncated);
          setSearchError(undefined);
          setSearching(false);
        },
        (e) => {
          if (!live) return;
          setResults([]);
          setTruncated(false);
          setSearchError(errorText(e));
          setSearching(false);
        },
      );
    }, 180);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, query, showAll, reloads]);

  const toggle = (dir: string) => {
    setOpen((current) => {
      const next = new Set(current);
      if (next.has(dir)) next.delete(dir);
      else {
        next.add(dir);
        if (!dirs.has(dir)) loadDir(dir);
      }
      return next;
    });
  };

  /** Open a file in a tab (or bring its existing tab forward) and reveal it in the tree. */
  const showInPane = (path: string, at?: number) => {
    setTabs((current) => addTab(current, path));
    setActive(path);
    setLine(at);
    const ups = parentDirs(path);
    setOpen((current) => new Set([...current, "", ...ups]));
    for (const dir of ups) if (!dirs.has(dir)) loadDir(dir);
  };

  /** An `.html` file is a page, not source: it opens in a browser tab. */
  const openPath = (path: string, at?: number) => {
    openHtmlOrFallback(scope, path, () => showInPane(path, at));
  };

  /** Back to the tree; the open tabs stay. */
  const clear = () => {
    setActive(null);
    setLine(undefined);
  };

  /** Close one tab; the next one takes its place, or the pane goes back to the tree. */
  const closeTab = (path: string) => {
    const next = closeTabState(tabs, active, path);
    setTabs(next.tabs);
    if (active === path) {
      setActive(next.active);
      setLine(undefined);
    }
  };

  const reload = () => setReloads((n) => n + 1);

  return {
    showAll,
    setShowAll,
    dirs,
    open,
    root,
    tabs,
    active,
    line,
    setLine,
    file,
    reloads,
    status,
    query,
    setQuery,
    results,
    truncated,
    searching,
    searchError,
    toggle,
    openPath,
    clear,
    closeTab,
    reload,
    setFile,
  };
}

/** The 文件 pane: tabs and content beside the tree when it is wide enough, otherwise in turn. */
export function FilesPane({ scope }: { scope: FileScope }) {
  const key = scopeKey(scope);
  const [saved] = useState(() => remembered.get(key));
  const b = usePaneBrowser(scope, saved);
  const [wide, setWide] = useState(false);
  const [treeWidth, setTreeWidth] = useState<number | null>(readTreeWidth);
  const [treeCollapsed, setTreeCollapsed] = useState(readTreeCollapsed);
  const box = useRef<HTMLDivElement>(null);
  const [source, setSource] = useState<Record<string, boolean>>({});
  const [outline, setOutline] = useState(true);
  const notice = useCopyNotice();
  const { can } = usePlatform();
  const marks = useMemo(() => changeIndex(b.status), [b.status]);
  const loaded = loadedOf(b.file);
  const markdown = !!loaded && langOf(loaded.path) === "md";
  const headings = useMemo(() => (markdown && loaded?.text ? outlineOf(loaded.text) : []), [markdown, loaded?.text]);
  const sourceOfActive = b.active ? (source[b.active] ?? !!b.line) : false;

  // The panel's own width decides the layout, not the window's: it may sit in either dock.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setWide(el.getBoundingClientRect().width >= WIDE_PANE);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    if (!wide || treeCollapsed || treeWidth === null) el.style.removeProperty("--fp-tree-width");
    else el.style.setProperty("--fp-tree-width", `${treeWidth}px`);
  }, [wide, treeCollapsed, treeWidth]);

  const setCollapsed = (next: boolean) => {
    setTreeCollapsed(next);
    try {
      localStorage.setItem(TREE_COLLAPSED_KEY, next ? "1" : "0");
    } catch {
      // Ignore storage failures.
    }
  };

  const onTreeResizeDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    const el = box.current;
    if (!el || e.button !== 0) return;
    e.preventDefault();
    const rect = el.getBoundingClientRect();
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => {
      const max = Math.min(TREE_MAX, Math.max(TREE_MIN, rect.width - 220));
      const next = Math.min(max, Math.max(TREE_MIN, rect.right - ev.clientX));
      setTreeWidth(next);
      writeTreeWidth(next);
    };
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  useEffect(() => {
    remembered.set(key, { tabs: b.tabs, active: b.active, open: b.open, showAll: b.showAll });
  }, [key, b.tabs, b.active, b.open, b.showAll]);

  // A line from a document link is about the source.
  useEffect(() => {
    if (b.active && b.line) setSource((current) => (current[b.active!] ? current : { ...current, [b.active!]: true }));
  }, [b.active, b.line]);

  const refresh = (
    <button className="ghost icon" onClick={b.reload} title="重新读取" aria-label="重新读取">
      <RefreshCw size={14} />
    </button>
  );

  const collapseButton = wide ? (
    <button
      type="button"
      className={`ghost icon ${styles.collapseBtn}`}
      onClick={() => setCollapsed(true)}
      title="收起文件树"
      aria-label="收起文件树"
    >
      <PanelRightClose size={14} aria-hidden="true" />
    </button>
  ) : null;

  const tree = (
    <FilesTree
      root={b.root}
      showAll={b.showAll}
      onShowAll={b.setShowAll}
      refresh={b.active ? null : refresh}
      collapseButton={collapseButton}
      dirs={b.dirs}
      open={b.open}
      selected={b.active}
      onToggle={b.toggle}
      onPick={b.openPath}
      marks={marks}
      query={b.query}
      onQuery={b.setQuery}
      results={b.results}
      truncated={b.truncated}
      searching={b.searching}
      searchError={b.searchError}
    />
  );

  const setActiveSource = (value: boolean) => {
    if (b.active) setSource((current) => ({ ...current, [b.active!]: value }));
  };

  const openExternal = (path: string, appId?: string) => {
    window.crossagents
      ?.openPath?.(scopePath(scope), path, appId, b.line)
      .then(({ copy }) => notice.show(copy))
      .catch((e) => b.setFile({ error: errorText(e) }));
  };

  const main = b.active ? (
    <div className="fp-main">
      <FileTabs tabs={b.tabs} active={b.active} onPick={b.openPath} onClose={b.closeTab} narrow={!wide} onBack={b.clear} />
      <FileCrumbs
        path={b.active}
        line={b.line}
        title={loaded?.abs_path}
        markdown={markdown}
        source={sourceOfActive}
        onSource={setActiveSource}
        outline={outline}
        onOutline={setOutline}
        canOutline={headings.length > 0}
        onZoom={() => b.active && openFile({ scope, path: b.active, line: b.line })}
        onReload={b.reload}
        canOpen={can.openPath && !!loaded}
        onOpen={openExternal}
      />
      {notice.visible && <div className="fv-banner" role="status">打开的是副本，改动不会写回主机</div>}
      <section className="fv-code-pane">
        <CodePreview
          scope={scope}
          file={b.file}
          line={b.line}
          onLine={b.setLine}
          nonce={b.reloads}
          onFollow={(path, at) => b.openPath(path, at)}
          canOpenExternal={can.openPath}
          source={markdown ? sourceOfActive : undefined}
          onSource={markdown ? setActiveSource : undefined}
          outline={outline}
          onOutline={setOutline}
          useResolve={useResolved}
        />
      </section>
    </div>
  ) : (
    <div className="fp-main fp-blank">
      <div className="fv-empty">
        从{wide ? (treeCollapsed ? "右上角展开文件树后" : "右侧") : "文件列表"}打开一个文件。
      </div>
    </div>
  );

  return (
    <div ref={box} className={`fp ${wide ? "fp-wide" : "fp-narrow"}`}>
      {wide ? (
        <>
          {main}
          {!treeCollapsed ? (
            <>
              <div
                className={styles.resizer}
                role="separator"
                aria-orientation="vertical"
                title="拖动调整文件树宽度，双击还原"
                onPointerDown={onTreeResizeDown}
                onDoubleClick={() => {
                  setTreeWidth(null);
                  writeTreeWidth(null);
                }}
              />
              <aside className={`fp-tree ${styles.treeAside}`}>{tree}</aside>
            </>
          ) : (
            <aside className={styles.collapsedRail} aria-label="文件树已收起">
              <button
                type="button"
                className={styles.railButton}
                onClick={() => setCollapsed(false)}
                title="展开文件树"
                aria-label="展开文件树"
              >
                <PanelRightOpen size={14} aria-hidden="true" />
              </button>
              <span className={styles.railLabel}>文件树</span>
            </aside>
          )}
        </>
      ) : b.active ? (
        main
      ) : (
        tree
      )}
    </div>
  );
}
