// The phone's swipe-from-the-left-edge back gesture (moved out of App.tsx unchanged in behaviour):
// the pushed screen follows the finger, and past a quarter of the width (at most 88px) it slides
// away and `onBack` runs. Ignored while an overlay holds Back, over a code block or a dialog.
import { useEffect, useRef, type TouchEvent as ReactTouchEvent } from "react";
import { hasActiveBackOverlay } from "../lib/backStack";

type SwipeState = { tracking: boolean; active: boolean; startX: number; startY: number; dx: number; timer: number | null };

const EDGE = 32;
const SKIP = "[role='dialog'], .ca-sheet, .ca-sheet-backdrop, .menu, .more-menu, .table-scroll, .ca-dir-crumbs, pre, input[type='range']";

export function useSwipeBack({ enabled, resetKey, onBack }: { enabled: boolean; resetKey: string; onBack: () => void }) {
  const ref = useRef<HTMLDivElement | null>(null);
  const state = useRef<SwipeState>({ tracking: false, active: false, startX: 0, startY: 0, dx: 0, timer: null });
  const back = useRef(onBack);
  back.current = onBack;

  // A new screen starts from rest.
  useEffect(() => {
    const s = state.current;
    if (s.timer !== null) {
      window.clearTimeout(s.timer);
      s.timer = null;
    }
    s.tracking = false;
    s.active = false;
    s.dx = 0;
    const el = ref.current;
    if (el) {
      el.style.transform = "";
      el.style.transition = "";
    }
    return () => {
      if (s.timer !== null) {
        window.clearTimeout(s.timer);
        s.timer = null;
      }
    };
  }, [resetKey]);

  const rest = (el: HTMLElement) => {
    el.style.transition = "";
    el.style.transform = "";
  };

  const onTouchStart = (e: ReactTouchEvent<HTMLDivElement>) => {
    if (!enabled || hasActiveBackOverlay() || e.touches.length !== 1) return;
    const touch = e.touches[0];
    if (touch.clientX > EDGE) return;
    if ((e.target as HTMLElement | null)?.closest(SKIP)) return;
    const s = state.current;
    if (s.timer !== null) {
      window.clearTimeout(s.timer);
      s.timer = null;
    }
    s.tracking = true;
    s.active = false;
    s.startX = touch.clientX;
    s.startY = touch.clientY;
    s.dx = 0;
  };

  const onTouchMove = (e: ReactTouchEvent<HTMLDivElement>) => {
    const s = state.current;
    if (!s.tracking || e.touches.length !== 1) return;
    if (hasActiveBackOverlay()) {
      s.tracking = false;
      s.active = false;
      if (ref.current) rest(ref.current);
      return;
    }
    const touch = e.touches[0];
    const dx = touch.clientX - s.startX;
    const dy = touch.clientY - s.startY;
    if (!s.active) {
      if (Math.abs(dy) > 12 && Math.abs(dy) >= Math.abs(dx)) {
        s.tracking = false;
        return;
      }
      if (dx > 10 && dx > Math.abs(dy) * 1.4) s.active = true;
      else return;
    }
    s.dx = Math.max(0, dx);
    const el = ref.current;
    if (el) {
      el.style.transition = "none";
      el.style.transform = `translate3d(${s.dx}px, 0, 0)`;
    }
  };

  const onTouchEnd = () => {
    const s = state.current;
    if (!s.tracking) return;
    const wasActive = s.active;
    const dx = s.dx;
    s.tracking = false;
    s.active = false;
    s.dx = 0;
    const el = ref.current;
    if (!wasActive || !el) return;
    const threshold = Math.min(88, window.innerWidth * 0.25);
    const done = !hasActiveBackOverlay() && dx >= threshold;
    el.style.transition = `transform ${done ? 150 : 220}ms cubic-bezier(0.32, 0.72, 0, 1)`;
    el.style.transform = done ? "translate3d(100%, 0, 0)" : "translate3d(0, 0, 0)";
    s.timer = window.setTimeout(
      () => {
        s.timer = null;
        if (ref.current) rest(ref.current);
        if (done && !hasActiveBackOverlay()) back.current();
      },
      done ? 135 : 220,
    );
  };

  const handlers = enabled ? { onTouchStart, onTouchMove, onTouchEnd, onTouchCancel: onTouchEnd } : {};
  return { ref, handlers };
}
