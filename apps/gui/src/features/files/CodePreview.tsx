import { useEffect, useId, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronRight, ChevronsDownUp, ChevronsUpDown, List } from "lucide-react";
import { computeFoldRanges, hiddenLinesForFolds } from "../../lib/codeFold";
import { outlineOf } from "../../lib/files";
import { highlight, langOf } from "../../lib/highlight";
import type { ProseRuntime } from "../../ui/Prose";
import { MarkdownPreview } from "./MarkdownPreview";
import { formatBytes, loadedOf, type FileScope, type FileState } from "./model";
import fs from "./Files.module.css";
import styles from "./FileViewer.module.css";

/** Preview/source and the outline's on/off, shared by the pane and the popup. */
export function DisplayControls({
  source,
  onSource,
  outline,
  onOutline,
  canOutline,
}: {
  source: boolean;
  onSource: (value: boolean) => void;
  outline: boolean;
  onOutline: (value: boolean) => void;
  canOutline: boolean;
}) {
  return (
    <>
      <div className="segmented small" role="tablist" aria-label="Markdown 显示方式">
        <button role="tab" aria-selected={!source} className={!source ? "active" : ""} onClick={() => onSource(false)}>
          预览
        </button>
        <button role="tab" aria-selected={source} className={source ? "active" : ""} onClick={() => onSource(true)}>
          源码
        </button>
      </div>
      {canOutline && (
        <button
          className={`ghost icon ${outline ? "on" : ""}`}
          onClick={() => onOutline(!outline)}
          title={outline ? "隐藏大纲" : "显示大纲"}
          aria-pressed={outline}
          aria-label={outline ? "隐藏大纲" : "显示大纲"}
        >
          <List size={14} />
        </button>
      )}
    </>
  );
}

/** Props-only file body: syntax-highlighted source lines, rendered Markdown, or empty/binary states. */
export function CodePreview({
  scope,
  file,
  line,
  onLine,
  nonce,
  onFollow,
  canOpenExternal,
  source,
  onSource,
  outline,
  onOutline,
  useResolve,
}: {
  scope: FileScope;
  file: FileState;
  line?: number;
  onLine: (n: number) => void;
  nonce: number;
  /** A link in a rendered document was clicked; the path is from the workspace root. */
  onFollow: (path: string, line?: number) => void;
  canOpenExternal: boolean;
  /** Controlled from the pane's breadcrumb; omitted in the popup, which shows its own bar. */
  source?: boolean;
  onSource?: (value: boolean) => void;
  outline?: boolean;
  onOutline?: (value: boolean) => void;
  useResolve?: ProseRuntime["useResolve"];
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const uid = useId().replace(/:/g, "");
  const text = file && file !== "loading" && !("error" in file) && !file.binary ? (file.text ?? "") : null;
  const lang = file && file !== "loading" && !("error" in file) ? langOf(file.path) : "text";
  const filePath = loadedOf(file)?.path ?? "";
  const lines = useMemo(() => (text === null ? [] : highlight(text, lang)), [text, lang]);
  const foldRanges = useMemo(() => (text === null ? new Map<number, number>() : computeFoldRanges(text, lang)), [text, lang]);
  const [folded, setFolded] = useState<Set<number>>(() => new Set());
  // A link to a line is about the source; otherwise the person's choice holds from file to file.
  const [choice, setChoice] = useState<boolean | null>(null);
  const [ownOutline, setOwnOutline] = useState(true);
  const controlled = source !== undefined;
  useEffect(() => {
    setFolded(new Set());
  }, [filePath]);
  useEffect(() => {
    if (!controlled && line) setChoice(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nonce]);
  // Ensure jumping to a target line automatically unfolds any collapsed block containing it.
  useEffect(() => {
    if (!line || foldRanges.size === 0) return;
    setFolded((prev) => {
      let changed = false;
      const next = new Set(prev);
      for (const start of prev) {
        const end = foldRanges.get(start);
        if (end && line > start && line <= end) {
          next.delete(start);
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [line, foldRanges]);
  const hiddenLines = useMemo(() => hiddenLinesForFolds(folded, foldRanges), [folded, foldRanges]);
  const toggleFold = (startLine: number) => {
    setFolded((prev) => {
      const next = new Set(prev);
      if (next.has(startLine)) next.delete(startLine);
      else next.add(startLine);
      return next;
    });
  };
  const allFolded = foldRanges.size > 0 && folded.size === foldRanges.size;
  const toggleFoldAll = () => {
    setFolded(allFolded ? new Set() : new Set(foldRanges.keys()));
  };
  const showSource = source ?? choice ?? !!line;
  const rendered = lang === "md" && !showSource;
  const showOutline = outline ?? ownOutline;
  const docLinks = { dir: filePath.slice(0, Math.max(0, filePath.lastIndexOf("/"))), open: onFollow };
  const headings = useMemo(() => (lang === "md" && text !== null ? outlineOf(text) : []), [lang, text]);
  const headingIds = useMemo(() => headings.map((heading) => `${uid}-h${heading.index}`), [uid, headings]);
  const setSource = onSource ?? setChoice;
  const setOutline = onOutline ?? setOwnOutline;

  // Bring the wanted line into view once the file is there.
  useEffect(() => {
    if (!line || !lines.length) return;
    const el = scroller.current?.querySelector<HTMLElement>(`[data-line="${line}"]`);
    el?.scrollIntoView({ block: "center" });
  }, [line, lines, nonce, showSource]);

  if (!file || file === "loading") return <div className={fs.fvEmpty}>正在读取文件…</div>;
  if ("error" in file) return <div className={`${fs.fvEmpty} ${fs.err}`}>{file.error}</div>;
  if (file.binary) {
    return (
      <div className={fs.fvEmpty}>
        <strong>这是一个二进制文件</strong>
        <span>
          {formatBytes(file.size)}，无法以文本显示。
          {canOpenExternal ? "可以用右上角的「打开方式」选择程序查看。" : ""}
        </span>
      </div>
    );
  }
  return (
    <div className={fs.fvCodeWrap}>
      {file.truncated && (
        <div className={fs.fvBanner}>
          文件较大（{formatBytes(file.size)}），只显示了前 1 MB 的内容。
        </div>
      )}
      {line && line > lines.length && <div className={fs.fvBanner}>文件只有 {lines.length} 行，没有第 {line} 行。</div>}
      {lang === "md" && !controlled && (
        <div className={fs.fvMdBar}>
          <DisplayControls
            source={showSource}
            onSource={(value) => setSource(value)}
            outline={showOutline}
            onOutline={(value) => setOutline(value)}
            canOutline={headings.length > 0}
          />
        </div>
      )}
      {rendered ? (
        <MarkdownPreview
          text={text ?? ""}
          scope={scope}
          links={docLinks}
          headings={headings}
          headingIds={headingIds}
          outline={showOutline}
          useResolve={useResolve}
        />
      ) : (
        <>
          {foldRanges.size > 0 && (
            <div className={styles.codeToolbar}>
              <button
                type="button"
                className="ghost small"
                onClick={toggleFoldAll}
                title={allFolded ? "展开所有折叠代码块" : "折叠所有函数与代码块"}
              >
                {allFolded ? <ChevronsUpDown size={13} /> : <ChevronsDownUp size={13} />}
                {allFolded ? "展开全部" : "折叠函数"}
              </button>
            </div>
          )}
          <div className={fs.fvCode} ref={scroller}>
            <table>
              <tbody>
                {lines.map((toks, i) => {
                  const lineNum = i + 1;
                  if (hiddenLines.has(lineNum)) return null;
                  const foldEnd = foldRanges.get(lineNum);
                  const isFolded = foldEnd !== undefined && folded.has(lineNum);
                  const foldedCount = foldEnd !== undefined ? foldEnd - lineNum : 0;
                  return (
                    <tr key={i} data-line={lineNum} className={line === lineNum ? "hit" : ""}>
                      <td className="ln">
                        <button
                          type="button"
                          className={styles.lnBtn}
                          onClick={() => onLine(lineNum)}
                          aria-label={`定位到第 ${lineNum} 行`}
                        >
                          {lineNum}
                        </button>
                      </td>
                      <td className={styles.foldCol}>
                        {foldEnd !== undefined && (
                          <button
                            type="button"
                            className={`${styles.foldBtn} ${isFolded ? styles.foldBtnFolded : ""}`}
                            onClick={() => toggleFold(lineNum)}
                            title={isFolded ? `展开 ${foldedCount} 行` : `折叠至第 ${foldEnd} 行`}
                            aria-label={isFolded ? `展开第 ${lineNum} 行` : `折叠第 ${lineNum} 行`}
                            aria-expanded={!isFolded}
                          >
                            {isFolded ? <ChevronRight size={12} /> : <ChevronDown size={12} />}
                          </button>
                        )}
                      </td>
                      <td className="src">
                        {toks.length === 0
                          ? "\u200b"
                          : toks.map((t, j) =>
                              t.k === "plain" ? (
                                t.s
                              ) : (
                                <span key={j} className={`hl-${t.k}`}>
                                  {t.s}
                                </span>
                              ),
                            )}
                        {isFolded && (
                          <button
                            type="button"
                            className={styles.foldPill}
                            onClick={() => toggleFold(lineNum)}
                            title={`展开隐藏的 ${foldedCount} 行`}
                          >
                            … {foldedCount} 行
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </>
      )}
    </div>
  );
}
