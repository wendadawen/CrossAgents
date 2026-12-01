import { useEffect, useId, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useBackHandler } from "../lib/useBackHandler";
import { usePlatform } from "../platform";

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
  children,
}: {
  open: boolean;
  title: ReactNode;
  onClose: () => void;
  footer?: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  const { layout } = usePlatform();
  const narrow = layout === "narrow";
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
    const reduced =
      typeof matchMedia !== "undefined" &&
      matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduced) {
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
  }, [open, rendered]);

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
      className={`ca-sheet-backdrop ${closing ? "closing" : ""}`.trim()}
      data-narrow={narrow ? "true" : undefined}
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className={`ca-sheet ${closing ? "closing" : ""} ${className}`.trim()}>
        <div className="ca-sheet-grabber" aria-hidden="true" />
        <div className="ca-sheet-head">
          <div id={headingId} className="ca-sheet-title">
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
        <div className="ca-sheet-body">{children}</div>
        {footer && <div className="ca-sheet-foot">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}
