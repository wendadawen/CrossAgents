import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { computePopoverPosition, getVisualViewportBox, type PopoverPosition } from "./floating.ts";
import styles from "./Tooltip.module.css";

export type TooltipProps = {
  /** The detail. Never the only place a meaning lives. */
  text: string;
  children: ReactNode;
};

/** Shows `text` next to its child on mouse hover or keyboard focus. */
export function Tooltip({ text, children }: TooltipProps) {
  const id = useId();
  const wrap = useRef<HTMLSpanElement>(null);
  const tip = useRef<HTMLSpanElement>(null);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<PopoverPosition | null>(null);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const update = () => {
      const a = wrap.current?.getBoundingClientRect();
      const t = tip.current?.getBoundingClientRect();
      if (!a || !t) return;
      setPos(computePopoverPosition({ anchor: a, bubble: { width: t.width, height: t.height }, viewport: getVisualViewportBox() }));
    };
    const vv = window.visualViewport;
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    vv?.addEventListener("resize", update);
    vv?.addEventListener("scroll", update);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
      vv?.removeEventListener("resize", update);
      vv?.removeEventListener("scroll", update);
    };
  }, [open, text]);

  return (
    <span
      ref={wrap}
      className={styles.wrap}
      aria-describedby={open ? id : undefined}
      onPointerEnter={(e) => {
        if (e.pointerType === "mouse") setOpen(true);
      }}
      onPointerLeave={(e) => {
        if (e.pointerType === "mouse") setOpen(false);
      }}
      onFocus={(e) => {
        try {
          if ((e.target as Element)?.matches?.(":focus-visible")) setOpen(true);
        } catch {
          setOpen(true);
        }
      }}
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
            style={
              pos
                ? { top: pos.top, left: pos.left, maxWidth: pos.maxWidth, maxHeight: pos.maxHeight }
                : { top: 0, left: 0, visibility: "hidden" }
            }
          >
            {text}
          </span>,
          document.body,
        )}
    </span>
  );
}
