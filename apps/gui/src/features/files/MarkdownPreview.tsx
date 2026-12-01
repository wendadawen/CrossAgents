import { useEffect, useRef, useState } from "react";
import { currentHeading, type Heading } from "../../lib/files";
import { DocLinksProvider, FileScopeProvider, Prose, type ProseRuntime } from "../../ui/Prose";
import type { FileScope } from "./model";

/** Rendered Markdown with the outline rail on its left; used by the pane and the popup. */
export function MarkdownPreview({
  text,
  scope,
  links,
  headings,
  headingIds,
  outline,
  useResolve,
}: {
  text: string;
  scope: FileScope;
  links: { dir: string; open: (path: string, line?: number) => void };
  headings: Heading[];
  headingIds: string[];
  outline: boolean;
  useResolve?: ProseRuntime["useResolve"];
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const [current, setCurrent] = useState(0);

  // Which heading's section is at the top, updated as the document scrolls.
  useEffect(() => {
    const box = scroll.current;
    if (!box) return;
    let frame = 0;
    const measure = () => {
      frame = 0;
      if (!headings.length) return;
      const top = box.getBoundingClientRect().top;
      const tops = headings.map((heading) => {
        const el = box.querySelector<HTMLElement>(`[data-heading="${heading.index}"]`);
        return el ? el.getBoundingClientRect().top - top + box.scrollTop : Number.POSITIVE_INFINITY;
      });
      setCurrent(Math.max(0, currentHeading(tops, box.scrollTop + 8)));
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    box.addEventListener("scroll", onScroll, { passive: true });
    frame = requestAnimationFrame(measure);
    return () => {
      box.removeEventListener("scroll", onScroll);
      if (frame) cancelAnimationFrame(frame);
    };
  }, [headings, text, outline]);

  const jump = (index: number) => {
    const box = scroll.current;
    const el = box?.querySelector<HTMLElement>(`[data-heading="${index}"]`);
    if (!box || !el) return;
    const top = el.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop - 8;
    box.scrollTo({ top, behavior: "smooth" });
  };

  return (
    <div className="md-view">
      {outline && headings.length > 0 && <Outline headings={headings} current={current} onJump={jump} />}
      <div className="fv-md" ref={scroll}>
        <FileScopeProvider value={scope}>
          <DocLinksProvider value={links}>
            <Prose doc text={text} headingIds={headingIds} runtime={useResolve ? { useResolve } : undefined} />
          </DocLinksProvider>
        </FileScopeProvider>
      </div>
    </div>
  );
}

/** A line per heading at the left edge; hovering opens the full list, the current one lit. */
function Outline({
  headings,
  current,
  onJump,
}: {
  headings: Heading[];
  current: number;
  onJump: (index: number) => void;
}) {
  return (
    <div className="md-outline" aria-label="文档大纲">
      <div className="md-outline-lines">
        {headings.map((heading) => (
          <button
            key={heading.index}
            className={`md-ol-line lvl-${heading.level} ${heading.index === current ? "on" : ""}`}
            onClick={() => onJump(heading.index)}
            title={heading.text}
            aria-label={`跳到 ${heading.text}`}
          >
            <span className="md-ol-bar" />
          </button>
        ))}
      </div>
      <div className="md-outline-pop" aria-label="标题列表">
        {headings.map((heading) => (
          <button
            key={heading.index}
            className={`md-ol-item lvl-${heading.level} ${heading.index === current ? "on" : ""}`}
            onClick={() => onJump(heading.index)}
            title={heading.text}
          >
            {heading.text}
          </button>
        ))}
      </div>
    </div>
  );
}
