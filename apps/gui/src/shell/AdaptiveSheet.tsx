import { useEffect, useId, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";

/**
 * Unified modal / bottom-sheet container:
 * renders as a centered dialog on wide screens (>= 760px) and slides up as a
 * rounded bottom sheet with safe-area padding on narrow screens (< 760px).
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
  const headingId = useId();

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  return createPortal(
    <div
      className="ca-sheet-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className={`ca-sheet ${className}`.trim()}>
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
