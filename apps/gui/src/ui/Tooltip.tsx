import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { placeFloating } from "./floating.ts";
import styles from "./Tooltip.module.css";

export type TooltipProps = {
  /** The detail. Never the only place a meaning lives. */
  text: string;
  children: ReactNode;
};

/** Shows `text` next to its child on hover or keyboard focus. */
export function Tooltip({ text, children }: TooltipProps) {
  const id = useId();
  const wrap = useRef<HTMLSpanElement>(null);
  const tip = useRef<HTMLSpanElement>(null);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const a = wrap.current?.getBoundingClientRect();
    const t = tip.current?.getBoundingClientRect();
    if (!a || !t) return;
    const p = placeFloating(
      { top: a.top, left: a.left + a.width / 2 - t.width / 2, width: 0, height: a.height },
      { width: t.width, height: t.height },
      { width: window.innerWidth, height: window.innerHeight },
      { align: "start", prefer: "below" },
    );
    setPos({ top: p.top, left: p.left });
  }, [open, text]);

  return (
    <span
      ref={wrap}
      className={styles.wrap}
      aria-describedby={open ? id : undefined}
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={() => setOpen(false)}
      onFocus={() => setOpen(true)}
      onBlur={() => setOpen(false)}
      onKeyDown={(e) => e.key === "Escape" && setOpen(false)}
    >
      {children}
      {open &&
        createPortal(
          <span
            ref={tip}
            id={id}
            role="tooltip"
            className={styles.tip}
            style={pos ? { top: pos.top, left: pos.left } : { top: 0, left: 0, visibility: "hidden" }}
          >
            {text}
          </span>,
          document.body,
        )}
    </span>
  );
}
