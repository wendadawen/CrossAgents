import { createContext, memo, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { codeFileTarget, docLinkPath } from "../lib/filelinks";
import { parseBlocks, parseInline, softBreaks, splitStableMarkdown, type Block, type Inline, type InlineMediaKind } from "../lib/markdown";
import { MermaidBlock } from "./MermaidBlock";
import { MathFormula } from "./MathFormula";
import styles from "./Prose.module.css";
import rw from "./RunWidgets.module.css";

/** Structural mirror of the hub's file scope, keeping `ui/` decoupled from the data layer. */
export type ProseFileScope =
  | { kind: "agent"; agent: string }
  | { kind: "run"; run: string }
  | { kind: "task"; run: string; task: string };

export type ImageLoad = { src?: string; error?: string };

export type ProseRuntime = {
  onOpenFile?: (target: { scope: ProseFileScope; path: string; line?: number }) => void;
  loadImage?: (agent: string, path: string) => Promise<ImageLoad>;
  useResolve?: (scope: ProseFileScope | null, path: string | undefined) => string | null | undefined;
  renderMedia?: (props: { kind: InlineMediaKind; alt: string; path: string; agent: string }) => ReactNode;
};

type ProseProps = {
  text: string;
  doc?: boolean;
  headingIds?: string[];
  runtime?: ProseRuntime;
};

const noopResolve = () => null;
let defaultProseRuntime: ProseRuntime = {};

/** Registers the app-level default prose runtime once at startup so callers do not re-wire it. */
export function registerDefaultProseRuntime(runtime: ProseRuntime) {
  defaultProseRuntime = runtime;
}

const ProseRuntimeContext = createContext<ProseRuntime | undefined>(undefined);

/** Active prose runtime (explicit prop -> context -> registered default). */
export function useProseRuntime(): ProseRuntime {
  return useContext(ProseRuntimeContext) ?? defaultProseRuntime;
}

/**
 * Whose files the paths in the prose below are relative to: a session's working directory, a
 * run's integration branch, a task's worktree. The innermost provider wins.
 */
const FileScopeContext = createContext<ProseFileScope | null>(null);
export const FileScopeProvider = FileScopeContext.Provider;
export const useFileScope = () => useContext(FileScopeContext);

/**
 * The document the prose below is: its links are relative to its folder and open where it is
 * shown, rather than in the viewer over the page.
 */
const DocLinksContext = createContext<{ dir: string; open: (path: string, line?: number) => void } | null>(null);
export const DocLinksProvider = DocLinksContext.Provider;

/** The agent whose conversation is on screen: local images are asked of the hub on its behalf. */
export const AgentImageContext = createContext<string | undefined>(undefined);

const ProseChunk = memo(function ProseChunk({ source, doc }: { source: string; doc: boolean }) {
  const blocks = useMemo(() => parseBlocks(source), [source]);
  return <>{renderBlocks(blocks, doc)}</>;
});

/**
 * Agent prose: fenced code blocks become `<pre>`, inline backticks `<code>`, blank lines
 * split paragraphs, and LaTeX math renders via KaTeX. Deliberately small; no HTML is ever
 * interpreted. `doc`: a Markdown file rather than a reply, so it keeps its heading levels and
 * its lines wrap freely.
 */
export const Prose = memo(function Prose({ text, doc = false, headingIds, runtime }: ProseProps) {
  const docBlocks = useMemo(() => (headingIds ? parseBlocks(text) : null), [text, headingIds]);
  const chunks = useMemo(() => (headingIds ? null : splitStableMarkdown(text)), [text, headingIds]);

  const content = docBlocks
    ? renderBlocks(docBlocks, doc, headingIds, { n: 0 })
    : chunks!.map((chunk, i) => <ProseChunk key={i} source={chunk} doc={doc} />);

  const inheritedRuntime = useContext(ProseRuntimeContext);
  const activeRuntime = runtime ?? inheritedRuntime ?? defaultProseRuntime;
  const body = <div className={doc ? "prose prose-doc" : "prose"}>{content}</div>;
  return <ProseRuntimeContext.Provider value={activeRuntime}>{body}</ProseRuntimeContext.Provider>;
});

/** A thumbnail that opens full size. */
export function ImageThumb({ src, alt, title }: { src: string; alt: string; title?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className={`thumb ${rw.thumb}`} onClick={() => setOpen(true)} title={title ?? alt}>
        <img src={src} alt={alt} />
      </button>
      {open && (
        <div className={rw.lightbox} onClick={() => setOpen(false)} role="dialog" aria-label={alt}>
          <img src={src} alt={alt} />
        </div>
      )}
    </>
  );
}

/** `git diff --stat` with the +/- bars coloured. */
export function DiffStat({ text }: { text: string }) {
  return (
    <div className={rw.diffstat}>
      {text.split("\n").map((line, i) => {
        const m = line.match(/^(.*\|\s*\d+\s)(\+*)(-*)\s*$/);
        return (
          <div key={i}>
            {m ? (
              <>
                {m[1]}
                <span className={rw.a}>{m[2]}</span>
                <span className={rw.d}>{m[3]}</span>
              </>
            ) : (
              line || " "
            )}
          </div>
        );
      })}
    </div>
  );
}

/** A markdown link to a file: a button opening the viewer (plain text without a scope). */
function FileLink({ path, line, children }: { path: string; line?: number; children: ReactNode }) {
  const scope = useFileScope();
  const doc = useContext(DocLinksContext);
  const { onOpenFile } = useProseRuntime();
  if (!scope || (!doc && !onOpenFile)) return <>{children}</>;
  return (
    <button
      className="file-link"
      title={line ? `${path} 第 ${line} 行` : path}
      onClick={() => (doc ? doc.open(docLinkPath(doc.dir, path), line) : onOpenFile?.({ scope, path, line }))}
    >
      {children}
    </button>
  );
}

/** Inline code: a link once the workspace confirms it names a file of the scope's workspace. */
function InlineCode({ text }: { text: string }) {
  const scope = useFileScope();
  const target = scope ? codeFileTarget(text) : undefined;
  const doc = useContext(DocLinksContext);
  const { onOpenFile, useResolve } = useProseRuntime();
  const resolveHook = useResolve ?? noopResolve;
  const found = resolveHook(target ? scope : null, target?.path);
  if (!scope || !target || !found || (!doc && !onOpenFile)) return <code>{text}</code>;
  return (
    <button
      className="file-link code"
      title={target.line ? `打开 ${found} 第 ${target.line} 行` : `打开 ${found}`}
      onClick={() => (doc ? doc.open(found, target.line) : onOpenFile?.({ scope, path: found, line: target.line }))}
    >
      {text}
    </button>
  );
}

/** `![alt](path)` in a reply. Outside a conversation there is no agent to ask: the path stays a link. */
function ProseImage({ alt, src, path }: { alt: string; src?: string; path?: string }) {
  const agent = useContext(AgentImageContext);
  const { loadImage } = useProseRuntime();
  const [loaded, setLoaded] = useState<ImageLoad>();
  useEffect(() => {
    if (!agent || !path || !loadImage) return;
    let live = true;
    setLoaded(undefined);
    void loadImage(agent, path).then((value) => {
      if (live) setLoaded(value);
    });
    return () => {
      live = false;
    };
  }, [agent, path, loadImage]);
  const shown = src ?? loaded?.src;
  if (shown) return <ImageThumb src={shown} alt={alt} title={alt || path} />;
  if (path && (!agent || !loadImage)) return <FileLink path={path}>{alt || path}</FileLink>;
  if (loaded?.error) return <span className="tool-image-error">{path}：{loaded.error}</span>;
  return <span className="tool-image-loading">{path}：加载中…</span>;
}

/** `![alt](path)` or `[label](audio/video)` in a reply: inline player or preview card via injected renderer. */
function ProseMedia({ kind, alt, path }: { kind: InlineMediaKind; alt: string; path: string }) {
  const agent = useContext(AgentImageContext);
  const { renderMedia } = useProseRuntime();
  if (!agent || !renderMedia) return <FileLink path={path}>{alt || path}</FileLink>;
  return <>{renderMedia({ kind, alt, path, agent })}</>;
}

/** A reply's headings sit inside a conversation, so they start small; a document's do not. */
const REPLY_HEADINGS = ["h3", "h3", "h4", "h5", "h6", "h6"] as const;
const DOC_HEADINGS = ["h1", "h2", "h3", "h4", "h5", "h6"] as const;

function alignClass(align: "left" | "center" | "right" | undefined): string | undefined {
  if (align === "left") return styles.alignLeft;
  if (align === "center") return styles.alignCenter;
  if (align === "right") return styles.alignRight;
  return undefined;
}

function renderBlocks(blocks: Block[], doc = false, headingIds?: string[], headings?: { n: number }): ReactNode[] {
  const flowing = (text: string) => renderInline(parseInline(doc ? softBreaks(text) : text));
  return blocks.map((b, i) => {
    switch (b.t) {
      case "p":
        return <p key={i}>{flowing(b.text)}</p>;
      case "h": {
        const H = (doc ? DOC_HEADINGS : REPLY_HEADINGS)[b.level - 1];
        const heading = headingIds ? headings!.n++ : undefined;
        return (
          <H key={i} id={heading === undefined ? undefined : headingIds![heading]} data-heading={heading}>
            {renderInline(parseInline(b.text))}
          </H>
        );
      }
      case "code":
        return b.lang.toLowerCase() === "mermaid" ? <MermaidBlock key={i} text={b.text} /> : <pre key={i}>{b.text}</pre>;
      case "math":
        return <MathFormula key={i} text={b.text} display />;
      case "list": {
        const items = b.items.map((item, j) => (
          <li key={j}>
            {flowing(item.text)}
            {item.children.length > 0 && renderBlocks(item.children, doc, headingIds, headings)}
          </li>
        ));
        return b.ordered ? (
          <ol key={i} start={b.start}>
            {items}
          </ol>
        ) : (
          <ul key={i}>{items}</ul>
        );
      }
      case "quote":
        return <blockquote key={i}>{renderBlocks(b.blocks, doc, headingIds, headings)}</blockquote>;
      case "hr":
        return <hr key={i} />;
      case "table":
        return (
          <div key={i} className="prose-table">
            <table>
              <thead>
                <tr>
                  {b.head.map((c, j) => (
                    <th key={j} className={alignClass(b.align[j])}>
                      {renderInline(parseInline(c))}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {b.rows.map((row, r) => (
                  <tr key={r}>
                    {row.map((c, j) => (
                      <td key={j} className={alignClass(b.align[j])}>
                        {renderInline(parseInline(c))}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
    }
  });
}

function renderInline(spans: Inline[]): ReactNode[] {
  return spans.map((s, i) => {
    switch (s.t) {
      case "text":
        return s.text;
      case "code":
        return <InlineCode key={i} text={s.text} />;
      case "math":
        return <MathFormula key={i} text={s.text} display={s.display} />;
      case "file":
        return (
          <FileLink key={i} path={s.path} line={s.line}>
            {renderInline(s.children)}
          </FileLink>
        );
      case "strong":
        return <strong key={i}>{renderInline(s.children)}</strong>;
      case "em":
        return <em key={i}>{renderInline(s.children)}</em>;
      case "del":
        return <del key={i}>{renderInline(s.children)}</del>;
      case "link":
        return (
          <a key={i} href={s.href} target="_blank" rel="noreferrer">
            {renderInline(s.children)}
          </a>
        );
      case "image":
        return <ProseImage key={i} alt={s.alt} src={s.src} path={s.path} />;
      case "media":
        return <ProseMedia key={i} kind={s.kind} alt={s.alt} path={s.path} />;
      case "br":
        return <br key={i} />;
    }
  });
}
