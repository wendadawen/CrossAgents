import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import type { FileStatusEntry } from "@bindings/FileStatusEntry";
import { api, errorText, scopeKey, scopePath } from "../../api";
import { useResolved } from "../../fileResolve";
import { changeIndex, outlineOf } from "../../lib/files";
import { langOf } from "../../lib/highlight";
import { usePlatform } from "../../platform";
import "../../files.css";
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

  const tree = (
    <FilesTree
      root={b.root}
      showAll={b.showAll}
      onShowAll={b.setShowAll}
      refresh={b.active ? null : refresh}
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

  const openExternal = (path: string) => {
    window.crossagents
      ?.openPath?.(scopePath(scope), path)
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
      {notice.visible && <div className="fv-banner" role="status">打开的是副本，改动不会写回中心</div>}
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
      <div className="fv-empty">从{wide ? "右侧" : "文件列表"}打开一个文件。</div>
    </div>
  );

  return (
    <div ref={box} className={`fp ${wide ? "fp-wide" : "fp-narrow"}`}>
      {wide ? (
        <>
          {main}
          <aside className="fp-tree">{tree}</aside>
        </>
      ) : b.active ? (
        main
      ) : (
        tree
      )}
    </div>
  );
}
