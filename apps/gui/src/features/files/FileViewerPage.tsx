import { useEffect, useRef, useState } from "react";
import { Copy, ExternalLink, FileCode, X } from "lucide-react";
import { api, errorText, scopeKey, scopePath } from "../../api";
import { resolvePath, useResolved } from "../../fileResolve";
import { writeClipboard } from "../../lib/clipboard";
import type { ChangeMark } from "../../lib/files";
import { langOf, type Lang } from "../../lib/highlight";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePlatform } from "../../platform";
import { useRoute } from "../../router";
import "../../files.css";
import { CodePreview } from "./CodePreview";
import {
  formatBytes,
  loadedOf,
  parentDirs,
  scopeLabel,
  type DirState,
  type FileScope,
  type FileState,
} from "./model";
import { closeFile, openFile, useCopyNotice, useCurrentFile, type CurrentOpenFile } from "./store";
import { TreeLevel } from "./TreeView";

type FileTarget = { path: string; line?: number; nonce: number };
const NO_MARKS: ChangeMark = { files: new Map(), dirs: new Set() };
const LANG_LABEL: Record<Lang, string> = {
  rs: "Rust",
  ts: "TypeScript",
  js: "JavaScript",
  json: "JSON",
  md: "Markdown",
  toml: "TOML",
  py: "Python",
  text: "纯文本",
};

/** Rendered once by App: the viewer, when a file is open. */
export function FileViewerHost() {
  const cur = useCurrentFile();
  const route = useRoute();
  const routeKey = route.join("/");
  const prevRoute = useRef(routeKey);
  useBackHandler(Boolean(cur), closeFile);
  useEffect(() => {
    if (prevRoute.current === routeKey) return;
    prevRoute.current = routeKey;
    closeFile();
  }, [routeKey]);
  if (!cur) return null;
  return <FileViewer key={scopeKey(cur.scope)} target={cur} />;
}

/** The tree, the file shown and how they load for the modal viewer. */
function useFileBrowser(scope: FileScope, target: FileTarget | null) {
  const [showAll, setShowAll] = useState(true);
  const [dirs, setDirs] = useState<Map<string, DirState>>(new Map());
  const [open, setOpen] = useState<Set<string>>(new Set([""]));
  const [root, setRoot] = useState("");
  const [path, setPath] = useState<string | null>(null);
  const [line, setLine] = useState<number | undefined>(target?.line);
  const [file, setFile] = useState<FileState>(null);

  const loadDir = (dir: string, all = showAll) => {
    setDirs((m) => new Map(m).set(dir, m.get(dir) && m.get(dir) !== "loading" ? m.get(dir)! : "loading"));
    api.filesTree(scope, dir, all).then(
      (r) => {
        if (dir === "") setRoot(r.root);
        setDirs((m) => new Map(m).set(dir, r.entries));
      },
      (e) => setDirs((m) => new Map(m).set(dir, { error: errorText(e) })),
    );
  };

  // The target: resolve it (it may be absolute or `./`), open its folders, load it.
  useEffect(() => {
    if (!target) return;
    let live = true;
    setLine(target.line);
    setFile("loading");
    resolvePath(scope, target.path).then((rel) => {
      if (!live) return;
      if (!rel) {
        setPath(target.path);
        setFile({ error: "文件不存在，或不在这个工作区内" });
        return;
      }
      setPath(rel);
      const ups = parentDirs(rel);
      setOpen((s) => new Set([...s, "", ...ups]));
      for (const d of ups) if (!dirs.has(d)) loadDir(d);
    });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target?.nonce]);

  // The tree's root, and everything again when ignored files are shown or hidden.
  useEffect(() => {
    setDirs(new Map());
    for (const d of open) loadDir(d, showAll);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showAll]);

  // The file itself.
  useEffect(() => {
    if (!path) return;
    let live = true;
    setFile("loading");
    api.filesContent(scope, path).then(
      (r) => live && setFile(r),
      (e) => live && setFile({ error: errorText(e) }),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, target?.nonce]);

  const toggle = (dir: string) => {
    setOpen((s) => {
      const next = new Set(s);
      if (next.has(dir)) next.delete(dir);
      else {
        next.add(dir);
        if (!dirs.has(dir)) loadDir(dir);
      }
      return next;
    });
  };

  const pick = (p: string) => {
    setLine(undefined);
    setPath(p);
  };

  return { showAll, setShowAll, dirs, open, root, path, line, setLine, file, setFile, toggle, pick };
}

function FileViewer({ target }: { target: CurrentOpenFile }) {
  const { scope } = target;
  const { showAll, setShowAll, dirs, open, root, path, line, setLine, file, setFile, toggle, pick } = useFileBrowser(scope, target);
  const [copied, setCopied] = useState(false);
  const notice = useCopyNotice();
  const { can } = usePlatform();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        closeFile();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const copy = () => {
    if (!path) return;
    writeClipboard(path)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })
      .catch(() => setCopied(false));
  };

  const openExternal = () => {
    if (!path) return;
    const opener = window.crossagents?.openPath;
    if (!opener) return;
    opener(scopePath(scope), path)
      .then(({ copy: wasCopied }) => notice.show(wasCopied))
      .catch((e) => setFile({ error: errorText(e) }));
  };

  const loaded = loadedOf(file);

  return (
    <div className="fv-backdrop" onMouseDown={(e) => e.target === e.currentTarget && closeFile()}>
      <div className="fv" role="dialog" aria-label="文件查看器">
        <header className="fv-head">
          <FileCode size={16} className="fv-head-icon" />
          <div className="fv-title">
            <div className="fv-path" title={loaded?.abs_path ?? path ?? ""}>
              {(path ?? target.path).split("/").map((seg, i, all) => (
                <span key={i} className={i === all.length - 1 ? "leaf" : ""}>
                  {seg}
                  {i < all.length - 1 && <span className="sep">/</span>}
                </span>
              ))}
              {line && <span className="fv-line-tag">第 {line} 行</span>}
            </div>
            <div className="fv-sub">
              {scopeLabel(scope)}
              {root && <> · {root}</>}
              {loaded && (
                <>
                  {" "}
                  · {formatBytes(loaded.size)}
                  {!loaded.binary && <> · {LANG_LABEL[langOf(loaded.path)]}</>}
                  {loaded.git_ref && <> · {loaded.git_ref}</>}
                </>
              )}
            </div>
          </div>
          <div className="fv-actions">
            <button className="ghost small" onClick={copy} disabled={!path} title="复制相对路径">
              <Copy size={14} /> {copied ? "已复制" : "复制路径"}
            </button>
            {can.openPath && (
              <button
                className="ghost small"
                disabled={!loaded}
                title="用系统默认程序打开这个文件"
                onClick={openExternal}
              >
                <ExternalLink size={14} /> 用默认程序打开
              </button>
            )}
            <button className="icon fv-close" onClick={closeFile} title="关闭（Esc）" aria-label="关闭">
              <X size={16} />
            </button>
          </div>
        </header>
        {notice.visible && <div className="fv-banner" role="status">打开的是副本，改动不会写回中心</div>}
        <div className="fv-body">
          <nav className="fv-tree">
            <div className="fv-tree-head">
              <span>文件</span>
              <div className="fv-ignored" title="显示被 .gitignore 忽略的文件">
                <span>显示忽略的文件</span>
                <button
                  className={`toggle ${showAll ? "on" : ""}`}
                  role="switch"
                  aria-checked={showAll}
                  onClick={() => setShowAll((v) => !v)}
                >
                  <span />
                </button>
              </div>
            </div>
            <div className="fv-tree-scroll">
              <TreeLevel
                dir=""
                depth={0}
                dirs={dirs}
                open={open}
                selected={path}
                onToggle={toggle}
                onPick={pick}
                marks={NO_MARKS}
              />
            </div>
          </nav>
          <section className="fv-code-pane">
            <CodePreview
              scope={scope}
              file={file}
              line={line}
              onLine={setLine}
              nonce={target.nonce}
              onFollow={(p, l) => openFile({ scope, path: p, line: l })}
              canOpenExternal={can.openPath}
              useResolve={useResolved}
            />
          </section>
        </div>
      </div>
    </div>
  );
}
