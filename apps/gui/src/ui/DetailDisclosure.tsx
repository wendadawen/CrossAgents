import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { AdaptiveSheet } from "./AdaptiveSheet";
import { CopyButton } from "./CopyControls";
import styles from "./DetailDisclosure.module.css";

/** Render the provided text verbatim, in a bounded, keyboard-scrollable and selectable region. */
export function DetailText({ text, heading, error = false }: { text: string; heading?: ReactNode; error?: boolean }) {
  return (
    <div className={styles.diagnostic}>
      {heading}
      <pre className={styles.text} tabIndex={0} data-detail-text data-error-detail={error || undefined}>{text}</pre>
      <CopyButton text={text} title="复制详情" className={styles.copy} />
    </div>
  );
}

type Content = { detail: string; children?: never } | { detail?: never; children: ReactNode };

type Props = Content & {
  summary: ReactNode;
  /** Inline content, a compact one-line row, or a chip in an already crowded surface. */
  mode?: "inline" | "row" | "sheet";
  label?: string;
  className?: string;
  triggerClassName?: string;
  bodyClassName?: string;
};

export function DetailDisclosure({
  summary, detail, children, mode = "inline", label, className, triggerClassName, bodyClassName,
}: Props) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const id = useId();
  const content = detail !== undefined ? <DetailText text={detail} /> : children;
  const bodyClass = [styles.body, bodyClassName].filter(Boolean).join(" ");

  useEffect(() => {
    if (open && mode === "row") root.current?.scrollIntoView({ block: "nearest" });
  }, [open, mode]);

  if (mode === "inline") {
    return (
      <details data-detail-disclosure className={[styles.disclosure, className].filter(Boolean).join(" ")}>
        <summary className={[styles.summary, triggerClassName].filter(Boolean).join(" ")}>{summary}</summary>
        <div className={bodyClass}>{content}</div>
      </details>
    );
  }

  const button = (
    <button ref={trigger} type="button" data-detail-trigger className={[styles.trigger, triggerClassName].filter(Boolean).join(" ")}
      aria-expanded={open} aria-controls={mode === "row" ? id : undefined}
      aria-haspopup={mode === "sheet" ? "dialog" : undefined}
      aria-label={mode === "row" ? (open ? "收起详情" : "展开详情") : typeof summary === "string" && label && !label.includes(summary) ? `${summary} · ${label}` : label}
      aria-describedby={mode === "row" ? `${id}-summary` : undefined}
      onClick={() => setOpen(value => !value)}>
      {mode === "row" ? <span id={`${id}-summary`} className={styles.rowSummary}>{summary}</span> : summary}
      <ChevronRight size={12} aria-hidden="true" className={styles.chevron} />
    </button>
  );

  if (mode === "sheet") {
    return (
      <>
        {button}
        <AdaptiveSheet open={open} title={<span className={styles.sheetTitle}>{label ?? "详情"}</span>} onClose={() => setOpen(false)} returnFocusRef={trigger} padded>
          <div className={bodyClass}>{content}</div>
        </AdaptiveSheet>
      </>
    );
  }

  return (
    <div ref={root} data-detail-disclosure className={[styles.disclosure, className].filter(Boolean).join(" ")}>
      {button}
      {open && <div id={id} className={bodyClass}>{content}</div>}
    </div>
  );
}
