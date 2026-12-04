import { useEffect, useId, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useBackHandler } from "../lib/useBackHandler";
import { usePlatform } from "../platform";
import s from "./AdaptiveSheet.module.css";

const SHEET_EXIT_MS = 190;

/**
 * Unified modal / bottom-sheet container:
 * renders as a centered dialog on wide screens (>= 720px) and slides up as a
 * rounded bottom sheet with safe-area padding on narrow screens (< 720px).
 */
export function AdaptiveSheet({
  open,
  title,
  onClose,
  footer,
  className = "",
  variant = "dialog",
  children,
}: {
  open: boolean;
  title: ReactNode;
  onClose: () => void;
  footer?: ReactNode;
  className?: string;
  variant?: "dialog" | "actions";
  children: ReactNode;
}) {
  const { layout, input, reducedMotion } = usePlatform();
  const narrow = layout === "narrow" || (variant === "actions" && input === "touch");
  const headingId = useId();
  const [rendered, setRendered] = useState(open);
  const [closing, setClosing] = useState(false);

  useEffect(() => {
    if (open) {
      setRendered(true);
      setClosing(false);
      return;
    }
    if (!rendered) return;
    if (reducedMotion) {
      setRendered(false);
      setClosing(false);
      return;
    }
    setClosing(true);
    const timer = window.setTimeout(() => {
      setRendered(false);
      setClosing(false);
    }, SHEET_EXIT_MS);
    return () => window.clearTimeout(timer);
  }, [open, rendered, reducedMotion]);

  useBackHandler(open, onClose);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!rendered) return null;

  return createPortal(
    <div
      className={`${s.backdrop} ca-sheet-backdrop ${closing ? s.closing : ""}`.trim()}
      data-narrow={narrow ? "true" : undefined}
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className={`${s.sheet} ca-sheet ${variant === "actions" ? s.actions : ""} ${closing ? s.closing : ""} ${className}`.trim()}>
        <div className={s.grabber} aria-hidden="true" />
        <div className={s.head}>
          <div id={headingId} className={s.title}>
            {title}
          </div>
          <button
            type="button"
            className="ghost icon small"
            onClick={onClose}
            aria-label="关闭"
          >
            <X size={16} />
          </button>
        </div>
        <div className={s.body}>{children}</div>
        {footer && <div className={s.foot}>{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}
