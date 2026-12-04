import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Copy, FileCode, PanelLeft, X } from "lucide-react";
import { useResolved } from "../../state/fileResolve";
import { writeClipboard } from "../../lib/clipboard";
import { langOf, type Lang } from "../../lib/highlight";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePlatform } from "../../platform";
import { useRoute } from "../../state/router";
import fs from "./Files.module.css";
import { FileContentView } from "./FileContentView";
import { OpenWithMenu } from "./OpenWithMenu";
import styles from "./FileViewer.module.css";
import { formatBytes, loadedOf, scopeKey, scopeLabel, type FileScope } from "./model";
import { closeFile, openFile, useCopyNotice, useCurrentFile, type CurrentOpenFile } from "./store";
import { EMPTY_MARKS, TreeLevel } from "./TreeView";
import { useScopeWorkspaceName } from "./useScopeWorkspace";
import { useWorkspaceFiles } from "./useWorkspaceFiles";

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
  const [path, setPath] = useState<string | null>(null);
  const [resolving, setResolving] = useState(false);
  const [resolveError, setResolveError] = useState<{ path: string; message: string } | null>(null);
  const resolveSeqRef = useRef(0);
  const ws = useWorkspaceFiles(scope, {
    initialShowAll: true,
    initialLine: target?.line,
    activePath: path,
    contentNonce: target?.nonce,
  });

  useEffect(() => {
    if (!target) return;
    const seq = ++resolveSeqRef.current;
    let live = true;
    setResolving(true);
    setResolveError(null);
    ws.setLine(target.line);
    ws.resolvePath(target.path).then(
      (rel) => {
        if (!live || resolveSeqRef.current !== seq) return;
        setResolving(false);
        if (!rel) {
          setPath(null);
          setResolveError({ path: target.path, message: "文件不存在，或不在这个工作区内" });
          return;
        }
        setResolveError(null);
        setPath(rel);
        ws.revealParents(rel);
      },
      (err) => {
        if (!live || resolveSeqRef.current !== seq) return;
        setResolving(false);
        setPath(null);
        setResolveError({ path: target.path, message: err instanceof Error ? err.message : String(err) });
      },
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target?.nonce]);

  const pick = (p: string) => {
    resolveSeqRef.current += 1;
    setResolving(false);
    setResolveError(null);
    ws.setLine(undefined);
    setPath(p);
  };

  const file = resolveError ? { error: resolveError.message } : resolving ? "loading" : ws.file;
  const shownPath = resolveError?.path ?? path;
  return { ...ws, file, path: shownPath, pick };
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
  const workspaceName = useScopeWorkspaceName(scope);
  const { showAll, setShowAll, dirs, open, root, path, line, setLine, file, toggle, pick, openExternal } = useFileBrowser(scope, target);
  const [copied, setCopied] = useState(false);
  const [treeOpen, setTreeOpen] = useState(false);
  const [dragging, setDragging] = useState(false);
  const notice = useCopyNotice();
  const { can, layout } = usePlatform();
  const narrow = layout === "narrow";
  const winRef = useRef<HTMLDivElement>(null);
  const rectRef = useRef<FloatingRect>(initialRect());
  const pointerCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => () => pointerCleanupRef.current?.(), []);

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

  const trackPointer = (onMove: (ev: PointerEvent) => void, onEnd?: () => void) => {
    pointerCleanupRef.current?.();
    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", finish);
      if (pointerCleanupRef.current === cleanup) pointerCleanupRef.current = null;
    };
    const finish = () => {
      cleanup();
      onEnd?.();
    };
    pointerCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", finish);
  };

  const startDrag = (e: ReactPointerEvent<HTMLElement>) => {
    if (narrow || e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button, a, input, [data-no-drag]")) return;
    e.preventDefault();
    const startX = e.clientX;
    const startY = e.clientY;
    const origin = { ...rectRef.current };
    setDragging(true);
    const onMove = (ev: PointerEvent) => {
      const next = clampRect({ ...origin, x: origin.x + (ev.clientX - startX), y: origin.y + (ev.clientY - startY) });
      rectRef.current = next;
      rememberedRect = next;
      applyRectVars(winRef.current, next);
    };
    trackPointer(onMove, () => setDragging(false));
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
        const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
        const maxW = Math.max(240, vw - 16);
        const minW = Math.min(420, maxW);
        const clampedW = Math.max(minW, Math.min(maxW, origin.w - dx));
        x = origin.x + (origin.w - clampedW);
        w = clampedW;
      }
      const next = clampRect({ x, y, w, h });
      rectRef.current = next;
      rememberedRect = next;
      applyRectVars(winRef.current, next);
    };
    trackPointer(onMove);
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

  const loaded = loadedOf(file);

  return (
    <div className={styles.floatingLayer}>
      <div
        ref={winRef}
        className={`${fs.fv} ${styles.floatingWindow} ${dragging ? styles.dragging : ""}`}
        role="dialog"
        aria-label="文件查看器"
      >
        <header className={`${fs.fvHead} ${styles.dragHead}`} onPointerDown={startDrag}>
          {!narrow && (
            <button
              type="button"
              className={`icon ${fs.fvClose} ${treeOpen ? "on" : ""}`}
              onClick={() => setTreeOpen((v) => !v)}
              title={treeOpen ? "收起文件目录" : "展开文件目录"}
              aria-label={treeOpen ? "收起文件目录" : "展开文件目录"}
              aria-pressed={treeOpen}
            >
              <PanelLeft size={15} />
            </button>
          )}
          <FileCode size={16} className={fs.fvHeadIcon} />
          <div className={fs.fvTitle}>
            <div className={fs.fvPath} title={loaded?.abs_path ?? path ?? ""}>
              {(path ?? target.path).split(/[\\/]/).filter(Boolean).map((seg, i, all) => (
                <span key={i} className={i === all.length - 1 ? "leaf" : ""}>
                  {seg}
                  {i < all.length - 1 && <span className="sep">/</span>}
                </span>
              ))}
              {line && <span className={fs.fvLineTag}>第 {line} 行</span>}
            </div>
            <div className={fs.fvSub} title={root || undefined} data-testid="file-viewer-workspace">
              {scopeLabel(scope)}
              {workspaceName && <> · {workspaceName}</>}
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
          <div className={fs.fvActions} data-no-drag>
            <button type="button" className="ghost small" onClick={copy} disabled={!path} title="复制相对路径">
              <Copy size={14} /> {copied ? "已复制" : "复制路径"}
            </button>
            {can.openPath && <OpenWithMenu disabled={!loaded} onOpen={(appId) => path && openExternal(path, appId, notice.show)} />}
            <button type="button" className={`icon ${fs.fvClose}`} onClick={closeFile} title="关闭（Esc）" aria-label="关闭">
              <X size={16} />
            </button>
          </div>
        </header>
        <div className={`${fs.fvBody} ${!treeOpen || narrow ? styles.bodyNoTree : ""}`}>
          {treeOpen && !narrow && (
            <nav className={fs.fvTree}>
              <div className={fs.fvTreeHead}>
                <span>文件</span>
                <div className={fs.fvIgnored} title="显示被 .gitignore 忽略的文件">
                  <span>显示忽略的文件</span>
                  <button type="button" className={`toggle ${showAll ? "on" : ""}`} role="switch" aria-checked={showAll} onClick={() => setShowAll((v) => !v)}>
                    <span />
                  </button>
                </div>
              </div>
              <div className={fs.fvTreeScroll}>
                <TreeLevel dir="" depth={0} dirs={dirs} open={open} selected={path} onToggle={toggle} onPick={pick} marks={NO_MARKS} />
              </div>
            </nav>
          )}
          <FileContentView
            scope={scope}
            file={file}
            line={line}
            onLine={setLine}
            nonce={target.nonce}
            onFollow={(p, l) => openFile({ scope, path: p, line: l })}
            canOpenExternal={can.openPath}
            copyNoticeVisible={notice.visible}
            useResolve={useResolved}
          />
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
