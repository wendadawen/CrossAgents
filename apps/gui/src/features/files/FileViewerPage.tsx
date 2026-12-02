import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Copy, FileCode, PanelLeft, X } from "lucide-react";
import { api, errorText, scopeKey, scopePath } from "../../api";
import { resolvePath, useResolved } from "../../fileResolve";
import { writeClipboard } from "../../lib/clipboard";
import { langOf, type Lang } from "../../lib/highlight";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePlatform } from "../../platform";
import { useRoute } from "../../router";
import "../../files.css";
import { CodePreview } from "./CodePreview";
import { OpenWithMenu } from "./OpenWithMenu";
import styles from "./FileViewer.module.css";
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
import { EMPTY_MARKS, TreeLevel } from "./TreeView";

type FileTarget = { path: string; line?: number; nonce: number };
const NO_MARKS = EMPTY_MARKS;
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

type FloatingRect = { x: number; y: number; w: number; h: number };
type ResizeEdge = "e" | "w" | "s" | "se" | "sw";

let rememberedRect: FloatingRect | null = null;

function clampRect(rect: FloatingRect): FloatingRect {
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 800;
  const minW = Math.min(420, vw - 16);
  const minH = Math.min(280, vh - 16);
  const w = Math.max(minW, Math.min(rect.w, vw - 16));
  const h = Math.max(minH, Math.min(rect.h, vh - 16));
  const x = Math.max(8, Math.min(rect.x, vw - Math.min(w, 160) - 8));
  const y = Math.max(8, Math.min(rect.y, vh - 48));
  return { x, y, w, h };
}

function initialRect(): FloatingRect {
  if (rememberedRect) return clampRect(rememberedRect);
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 800;
  const w = Math.min(760, Math.max(460, Math.round(vw * 0.56)));
  const h = Math.min(640, Math.max(360, Math.round(vh * 0.74)));
  const x = Math.max(16, vw - w - 24);
  const y = Math.max(24, Math.round((vh - h) / 2));
  return clampRect({ x, y, w, h });
}

function applyRectVars(el: HTMLElement | null, rect: FloatingRect) {
  if (!el) return;
  el.style.setProperty("--fv-x", `${Math.round(rect.x)}px`);
  el.style.setProperty("--fv-y", `${Math.round(rect.y)}px`);
  el.style.setProperty("--fv-w", `${Math.round(rect.w)}px`);
  el.style.setProperty("--fv-h", `${Math.round(rect.h)}px`);
}

function FileViewer({ target }: { target: CurrentOpenFile }) {
  const { scope } = target;
  const { showAll, setShowAll, dirs, open, root, path, line, setLine, file, setFile, toggle, pick } = useFileBrowser(scope, target);
  const [copied, setCopied] = useState(false);
  const [treeOpen, setTreeOpen] = useState(false);
  const [dragging, setDragging] = useState(false);
  const notice = useCopyNotice();
  const { can, layout } = usePlatform();
  const narrow = layout === "narrow";
  const winRef = useRef<HTMLDivElement>(null);
  const rectRef = useRef<FloatingRect>(initialRect());

  useLayoutEffect(() => {
    if (narrow) return;
    rectRef.current = clampRect(rectRef.current);
    applyRectVars(winRef.current, rectRef.current);
  }, [narrow]);

  useEffect(() => {
    if (narrow) return;
    const onResize = () => {
      rectRef.current = clampRect(rectRef.current);
      rememberedRect = rectRef.current;
      applyRectVars(winRef.current, rectRef.current);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [narrow]);

  const startDrag = (e: ReactPointerEvent<HTMLElement>) => {
    if (narrow || e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, a, input, [data-no-drag]")) return;
    e.preventDefault();
    const startX = e.clientX;
    const startY = e.clientY;
    const origin = { ...rectRef.current };
    setDragging(true);
    const onMove = (ev: PointerEvent) => {
      const next = clampRect({
        ...origin,
        x: origin.x + (ev.clientX - startX),
        y: origin.y + (ev.clientY - startY),
      });
      rectRef.current = next;
      rememberedRect = next;
      applyRectVars(winRef.current, next);
    };
    const onUp = () => {
      setDragging(false);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  const startResize = (edge: ResizeEdge) => (e: ReactPointerEvent<HTMLDivElement>) => {
    if (narrow || e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startY = e.clientY;
    const origin = { ...rectRef.current };
    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      let { x, y, w, h } = origin;
      if (edge === "e" || edge === "se") w = origin.w + dx;
      if (edge === "s" || edge === "se" || edge === "sw") h = origin.h + dy;
      if (edge === "w" || edge === "sw") {
        const clampedW = Math.max(420, origin.w - dx);
        x = origin.x + (origin.w - clampedW);
        w = clampedW;
      }
      const next = clampRect({ x, y, w, h });
      rectRef.current = next;
      rememberedRect = next;
      applyRectVars(winRef.current, next);
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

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

  const openExternal = (appId: string) => {
    if (!path) return;
    const opener = window.crossagents?.openPath;
    if (!opener) return;
    opener(scopePath(scope), path, appId, line)
      .then(({ copy: wasCopied }) => notice.show(wasCopied))
      .catch((e) => setFile({ error: errorText(e) }));
  };

  const loaded = loadedOf(file);

  return (
    <div className={styles.floatingLayer}>
      <div
        ref={winRef}
        className={`fv ${styles.floatingWindow} ${dragging ? styles.dragging : ""}`}
        role="dialog"
        aria-label="文件查看器"
      >
        <header className={`fv-head ${styles.dragHead}`} onPointerDown={startDrag}>
          {!narrow && (
            <button
              type="button"
              className={`icon fv-close ${treeOpen ? "on" : ""}`}
              onClick={() => setTreeOpen((v) => !v)}
              title={treeOpen ? "收起文件目录" : "展开文件目录"}
              aria-label={treeOpen ? "收起文件目录" : "展开文件目录"}
              aria-pressed={treeOpen}
            >
              <PanelLeft size={15} />
            </button>
          )}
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
          <div className="fv-actions" data-no-drag>
            <button className="ghost small" onClick={copy} disabled={!path} title="复制相对路径">
              <Copy size={14} /> {copied ? "已复制" : "复制路径"}
            </button>
            {can.openPath && <OpenWithMenu disabled={!loaded} onOpen={openExternal} />}
            <button className="icon fv-close" onClick={closeFile} title="关闭（Esc）" aria-label="关闭">
              <X size={16} />
            </button>
          </div>
        </header>
        {notice.visible && <div className="fv-banner" role="status">打开的是副本，改动不会写回主机</div>}
        <div className={`fv-body ${!treeOpen || narrow ? styles.bodyNoTree : ""}`}>
          {treeOpen && !narrow && (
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
          )}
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
        {!narrow && (
          <>
            <div className={styles.resizeE} onPointerDown={startResize("e")} aria-hidden="true" />
            <div className={styles.resizeW} onPointerDown={startResize("w")} aria-hidden="true" />
            <div className={styles.resizeS} onPointerDown={startResize("s")} aria-hidden="true" />
            <div className={styles.resizeSE} onPointerDown={startResize("se")} aria-hidden="true" />
            <div className={styles.resizeSW} onPointerDown={startResize("sw")} aria-hidden="true" />
          </>
        )}
      </div>
    </div>
  );
}
