import { useEffect, useRef, useState } from "react";
import { currentHeading, type Heading } from "../../lib/files";
import { DocLinksProvider, FileScopeProvider, Prose, type ProseRuntime } from "../../ui/Prose";
import fs from "./Files.module.css";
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
    <div className={fs.mdView}>
      {outline && headings.length > 0 && <Outline headings={headings} current={current} onJump={jump} />}
      <div className={fs.fvMd} ref={scroll}>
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
  const levelClass = (lvl: number) => fs[`lvl${lvl}`] ?? "";
  return (
    <div className={fs.mdOutline} aria-label="文档大纲">
      <div className={fs.mdOutlineLines}>
        {headings.map((heading) => (
          <button
            key={heading.index}
            className={`${fs.mdOlLine} ${levelClass(heading.level)} ${heading.index === current ? fs.on : ""}`}
            onClick={() => onJump(heading.index)}
            title={heading.text}
            aria-label={`跳到 ${heading.text}`}
          >
            <span className={fs.mdOlBar} />
          </button>
        ))}
      </div>
      <div className={fs.mdOutlinePop} aria-label="标题列表">
        {headings.map((heading) => (
          <button
            key={heading.index}
            className={`${fs.mdOlItem} ${levelClass(heading.level)} ${heading.index === current ? fs.on : ""}`}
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
