import { useEffect, useRef, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";

/** How long a finger rests on something before its menu opens (docs/design/v4 §6.0.1). */
export const LONG_PRESS_MS = 500;
/** A finger that moved this far is scrolling, not pressing. */
const SLOP = 10;

/**
 * A touch long press that opens `onPress` instead of the browser's own text selection or
 * context menu, with a short buzz on Android. Off (no handlers) when `enabled` is false, so a
 * mouse keeps its right click and its selection. The click a long press ends in is swallowed.
 */
export function useLongPress(onPress: () => void, enabled: boolean) {
  const press = useRef<{ x: number; y: number; timer: number } | null>(null);
  const fired = useRef(false);
  const latest = useRef(onPress);
  latest.current = onPress;
  const cancel = () => {
    if (press.current) window.clearTimeout(press.current.timer);
    press.current = null;
  };
  useEffect(() => cancel, []);
  if (!enabled) return {};
  return {
    onPointerDown: (e: ReactPointerEvent) => {
      if (e.pointerType !== "touch") return;
      fired.current = false;
      cancel();
      press.current = {
        x: e.clientX,
        y: e.clientY,
        timer: window.setTimeout(() => {
          press.current = null;
          fired.current = true;
          navigator.vibrate?.(10);
          latest.current();
        }, LONG_PRESS_MS),
      };
    },
    onPointerMove: (e: ReactPointerEvent) => {
      if (press.current && Math.hypot(e.clientX - press.current.x, e.clientY - press.current.y) > SLOP) cancel();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    // Android fires contextmenu on a long press as well: ours, not the browser's.
    onContextMenu: (e: ReactMouseEvent) => e.preventDefault(),
    onClickCapture: (e: ReactMouseEvent) => {
      if (!fired.current) return;
      fired.current = false;
      e.preventDefault();
      e.stopPropagation();
    },
  };
}
