import { useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useOverlay, useOverlayViewport } from "./overlayStack";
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
  returnFocusRef,
  dismissible = true,
  padded = false,
  children,
}: {
  open: boolean;
  title: ReactNode;
  onClose: () => void;
  footer?: ReactNode;
  className?: string;
  variant?: "dialog" | "actions";
  returnFocusRef?: RefObject<HTMLElement | null>;
  dismissible?: boolean;
  padded?: boolean;
  children: ReactNode;
}) {
  const { layout, input, reducedMotion } = usePlatform();
  const narrow = layout === "narrow" || (variant === "actions" && input === "touch");
  const headingId = useId();
  const [rendered, setRendered] = useState(open);
  const [closing, setClosing] = useState(false);
  const region = useRef<HTMLDivElement>(null);
  const viewport = useOverlayViewport(rendered);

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

  const layer = useOverlay({ active: open && rendered, region, onClose: () => { if (dismissible) onClose(); }, modal: true, returnFocusRef });

  if (!rendered) return null;
  const dismiss = () => { if (dismissible && layer.isTop()) onClose(); };

  return createPortal(
    <div
      ref={region}
      tabIndex={-1}
      inert={!open}
      style={{ top: viewport.offsetTop, left: viewport.offsetLeft, width: viewport.width, height: viewport.height }}
      className={`${s.backdrop} ca-sheet-backdrop ${closing ? s.closing : ""}`.trim()}
      data-narrow={narrow ? "true" : undefined}
      role="dialog"
      aria-modal={open || undefined}
      aria-hidden={!open || undefined}
      aria-labelledby={headingId}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) dismiss();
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
            onClick={dismiss}
            disabled={!dismissible}
            aria-label="关闭"
          >
            <X size={16} />
          </button>
        </div>
        <div className={`${s.body} ${padded ? s.padded : ""}`}>{children}</div>
        {footer && <div className={s.foot}>{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}
