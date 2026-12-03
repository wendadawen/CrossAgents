import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { createPortal } from "react-dom";
import { Info } from "lucide-react";
import { computePopoverPosition, getVisualViewportBox, type PopoverPosition } from "./floating";
import styles from "./InfoTip.module.css";

type DismissListener = () => void;
const activeTips = new Set<DismissListener>();

function dismissOtherTips(except: DismissListener) {
  for (const close of [...activeTips]) {
    if (close !== except) close();
  }
}

/**
 * Single canonical info tooltip across desktop and touch devices:
 * - Desktop mouse hover shows without trapping clicks
 * - Touch tap toggles open/closed reliably on every tap
 * - Portaled and clamped inside the viewport so bubbles never overflow narrow screens
 */
export function InfoTip({
  text,
  focusable = true,
  label,
}: {
  text: string;
  focusable?: boolean;
  label?: string;
}) {
  const [pinnedOpen, setPinnedOpen] = useState(false);
  const [hoverOpen, setHoverOpen] = useState(false);
  const [pos, setPos] = useState<PopoverPosition | null>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const bubbleRef = useRef<HTMLDivElement | null>(null);
  const tipId = useId();
  const open = pinnedOpen || hoverOpen;

  useEffect(() => {
    const dismiss = () => {
      setPinnedOpen(false);
      setHoverOpen(false);
    };
    activeTips.add(dismiss);
    if (open) dismissOtherTips(dismiss);
    return () => {
      activeTips.delete(dismiss);
    };
  }, [open]);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const updatePosition = () => {
      const trigger = triggerRef.current;
      const bubble = bubbleRef.current;
      if (!trigger || !bubble) return;
      const anchor = trigger.getBoundingClientRect();
      const vv = getVisualViewportBox();
      // Trigger scrolled out of sight: dismiss cleanly instead of floating in nowhere.
      if (anchor.bottom < vv.offsetTop || anchor.top > vv.offsetTop + vv.height || anchor.right < vv.offsetLeft || anchor.left > vv.offsetLeft + vv.width) {
        setPinnedOpen(false);
        setHoverOpen(false);
        return;
      }
      const next = computePopoverPosition({
        anchor,
        bubble: { width: bubble.offsetWidth, height: bubble.offsetHeight },
        viewport: vv,
      });
      setPos((prev) =>
        prev &&
        prev.left === next.left &&
        prev.top === next.top &&
        prev.maxWidth === next.maxWidth &&
        prev.maxHeight === next.maxHeight &&
        prev.placement === next.placement &&
        prev.arrowLeft === next.arrowLeft
          ? prev
          : next,
      );
    };
    updatePosition();
    const raf = requestAnimationFrame(updatePosition);
    return () => cancelAnimationFrame(raf);
  }, [open, text]);

  useEffect(() => {
    if (!open) return;
    const closeAll = () => {
      setPinnedOpen(false);
      setHoverOpen(false);
    };
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (!target) return;
      if (triggerRef.current?.contains(target) || bubbleRef.current?.contains(target)) return;
      closeAll();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeAll();
    };
    const onScroll = (e: Event) => {
      if (e.target instanceof Node && bubbleRef.current?.contains(e.target)) return;
      closeAll();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", closeAll);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", closeAll);
    };
  }, [open]);

  const onPointerEnter = (e: ReactPointerEvent<HTMLElement>) => {
    if (e.pointerType === "mouse") setHoverOpen(true);
  };
  const onPointerLeave = (e: ReactPointerEvent<HTMLElement>) => {
    if (e.pointerType === "mouse") setHoverOpen(false);
  };
  const onClick = (e: ReactMouseEvent<HTMLElement>) => {
    e.preventDefault();
    e.stopPropagation();
    setPinnedOpen((prev) => !prev);
  };
  const onFocus = (e: ReactFocusEvent<HTMLElement>) => {
    try {
      if (e.currentTarget.matches(":focus-visible")) setPinnedOpen(true);
    } catch {
      // Ignore selector errors in constrained engines.
    }
  };
  const onBlur = () => {
    setPinnedOpen(false);
  };
  const onKeyDown = (e: ReactKeyboardEvent<HTMLElement>) => {
    if (!focusable && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      e.stopPropagation();
      setPinnedOpen((prev) => !prev);
    } else if (e.key === "Escape" && open) {
      e.stopPropagation();
      setPinnedOpen(false);
      setHoverOpen(false);
    }
  };

  const icon = <Info size={13} strokeWidth={1.75} aria-hidden="true" />;
  const triggerAriaLabel = label ?? text;
  const arrowStyle: CSSProperties | undefined = pos ? { left: pos.arrowLeft } : undefined;

  const portal =
    open && typeof document !== "undefined"
      ? createPortal(
          <div
            ref={bubbleRef}
            id={tipId}
            role="tooltip"
            className={`info-tip-portal ${styles.portal} ${pos ? (pos.placement === "bottom" ? styles.placeBottom : styles.placeTop) : "measuring"}`}
            style={
              pos
                ? { left: pos.left, top: pos.top, maxWidth: pos.maxWidth, maxHeight: pos.maxHeight }
                : { left: 0, top: 0, maxWidth: Math.min(280, Math.max(120, getVisualViewportBox().width - 24)), visibility: "hidden" }
            }
          >
            {arrowStyle && <span className={styles.arrow} aria-hidden="true" style={arrowStyle} />}
            <span className="info-tip-text">{text}</span>
          </div>,
          document.body,
        )
      : null;

  return (
    <>
      {focusable ? (
        <button
          ref={(el) => { triggerRef.current = el; }}
          type="button"
          className={`info-tip ${styles.btn} ${open ? styles.isOpen : ""}`}
          aria-label={triggerAriaLabel}
          aria-expanded={open}
          aria-describedby={open ? tipId : undefined}
          onPointerEnter={onPointerEnter}
          onPointerLeave={onPointerLeave}
          onClick={onClick}
          onFocus={onFocus}
          onBlur={onBlur}
          onKeyDown={onKeyDown}
        >
          <span className={styles.icon} aria-hidden="true">
            {icon}
          </span>
        </button>
      ) : (
        <span
          ref={(el) => { triggerRef.current = el; }}
          className={`info-tip ${styles.btn} ${open ? styles.isOpen : ""}`}
          aria-label={triggerAriaLabel}
          aria-describedby={open ? tipId : undefined}
          onPointerEnter={onPointerEnter}
          onPointerLeave={onPointerLeave}
          onClick={onClick}
          onKeyDown={onKeyDown}
        >
          <span className={styles.icon} aria-hidden="true">
            {icon}
          </span>
        </span>
      )}
      {portal}
    </>
  );
}
