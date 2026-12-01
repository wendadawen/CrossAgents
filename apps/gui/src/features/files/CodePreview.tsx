import { useEffect, useId, useMemo, useRef, useState } from "react";
import { List } from "lucide-react";
import { outlineOf } from "../../lib/files";
import { highlight, langOf } from "../../lib/highlight";
import type { ProseRuntime } from "../../ui/Prose";
import { MarkdownPreview } from "./MarkdownPreview";
import { formatBytes, loadedOf, type FileScope, type FileState } from "./model";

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
  const lines = useMemo(() => (text === null ? [] : highlight(text, lang)), [text, lang]);
  // A link to a line is about the source; otherwise the person's choice holds from file to file.
  const [choice, setChoice] = useState<boolean | null>(null);
  const [ownOutline, setOwnOutline] = useState(true);
  const controlled = source !== undefined;
  useEffect(() => {
    if (!controlled && line) setChoice(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nonce]);
  const showSource = source ?? choice ?? !!line;
  const rendered = lang === "md" && !showSource;
  const showOutline = outline ?? ownOutline;
  const filePath = loadedOf(file)?.path ?? "";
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

  if (!file || file === "loading") return <div className="fv-empty">正在读取文件…</div>;
  if ("error" in file) return <div className="fv-empty err">{file.error}</div>;
  if (file.binary) {
    return (
      <div className="fv-empty">
        <strong>这是一个二进制文件</strong>
        <span>
          {formatBytes(file.size)}，无法以文本显示。
          {canOpenExternal ? "可以用右上角的「用默认程序打开」查看。" : ""}
        </span>
      </div>
    );
  }
  return (
    <div className="fv-code-wrap">
      {file.truncated && (
        <div className="fv-banner">
          文件较大（{formatBytes(file.size)}），只显示了前 1 MB 的内容。
        </div>
      )}
      {line && line > lines.length && <div className="fv-banner">文件只有 {lines.length} 行，没有第 {line} 行。</div>}
      {lang === "md" && !controlled && (
        <div className="fv-md-bar">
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
        <div className="fv-code" ref={scroller}>
          <table>
            <tbody>
              {lines.map((toks, i) => (
                <tr key={i} data-line={i + 1} className={line === i + 1 ? "hit" : ""}>
                  <td className="ln" onClick={() => onLine(i + 1)}>
                    {i + 1}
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
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
