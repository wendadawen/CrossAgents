// What a finger or the mouse does on a conversation row:
//  · mouse: press and move a little → the row is dragged;
//  · touch: press and hold still → the row's menu opens; keep going and move → it is dragged;
//    move before the hold is up → it is a scroll and nothing happens.
// The hook only follows the pointer and reports where the row was dropped; what a drop means
// (reorder, move to a project) is the caller's. Rows carry data-row-key, groups data-group-key.
import { useCallback, useEffect, useRef, useState, type HTMLAttributes } from "react";

export const LONG_PRESS_MS = 500;
/** A touch that moves more than this before the hold is up is a scroll. */
const SLOP_TOUCH = 10;
/** A mouse press that moves more than this starts a drag. */
const SLOP_MOUSE = 5;
const EDGE = 48;

export type DropTarget =
  | { kind: "row"; groupKey: string; key: string; after: boolean }
  | { kind: "group"; groupKey: string };

export type DragState = { key: string; groupKey: string; title: string; over: DropTarget | null };

export type RowGestureOptions = {
  /** May this row be dragged at all (archived rows and rows being renamed may not). */
  canDrag: (key: string) => boolean;
  titleOf: (key: string) => string;
  /** A long press on a touch screen: open the menu for the row's element. */
  onLongPress: (key: string, el: HTMLElement) => void;
  /** The menu is in the way once the finger moves on: close it. */
  onDragStart: () => void;
  onDrop: (key: string, from: string, target: DropTarget) => void;
};

type Press = {
  key: string;
  groupKey: string;
  el: HTMLElement;
  x: number;
  y: number;
  touch: boolean;
  id: number;
  timer: number | null;
  armed: boolean;
  dragging: boolean;
};

/** What ending a press means. A cancelled press (the browser took the touch to scroll, say) is
 *  cleaned up like a lifted one but never drops anything and leaves no click to swallow. */
export function endOfPress(p: { dragging: boolean; armed: boolean }, kind: "up" | "cancel"): { drop: boolean; swallowClick: boolean } {
  if (kind === "cancel") return { drop: false, swallowClick: false };
  return { drop: p.dragging, swallowClick: p.dragging || p.armed };
}

/** Short-lived click guard after a drag ends: suppresses at most one synthetic click on the
 *  same tick and clears itself via `setTimeout(0)` so a drag without a click never swallows a
 *  later click anywhere in the app. */
export function createClickSuppressor(
  schedule: (fn: () => void) => ReturnType<typeof setTimeout> = (fn) => setTimeout(fn, 0),
  cancel: (id: ReturnType<typeof setTimeout>) => void = (id) => clearTimeout(id),
) {
  let suppressed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const clear = () => {
    suppressed = false;
    if (timer !== undefined) {
      cancel(timer);
      timer = undefined;
    }
  };
  const arm = () => {
    clear();
    suppressed = true;
    timer = schedule(() => {
      suppressed = false;
      timer = undefined;
    });
  };
  const consume = () => {
    if (!suppressed) return false;
    clear();
    return true;
  };
  return { arm, consume, clear, isSuppressed: () => suppressed };
}

export function sameTarget(a: DropTarget | null, b: DropTarget | null): boolean {
  if (a === b) return true;
  if (!a || !b || a.kind !== b.kind || a.groupKey !== b.groupKey) return false;
  if (a.kind === "row" && b.kind === "row") return a.key === b.key && a.after === b.after;
  return true;
}

export function targetAt(x: number, y: number): DropTarget | null {
  const hit = document.elementFromPoint(x, y);
  const rowEl = hit?.closest<HTMLElement>("[data-row-key]");
  const groupEl = (rowEl ?? hit)?.closest<HTMLElement>("[data-group-key]");
  const groupKey = groupEl?.dataset.groupKey;
  if (!groupKey) return null;
  if (rowEl?.dataset.rowKey) {
    const box = rowEl.getBoundingClientRect();
    return { kind: "row", groupKey, key: rowEl.dataset.rowKey, after: y > box.top + box.height / 2 };
  }
  return { kind: "group", groupKey };
}

export function useRowGestures(opts: RowGestureOptions) {
  const optsRef = useRef(opts);
  optsRef.current = opts;
  const press = useRef<Press | null>(null);
  const ghost = useRef<HTMLDivElement>(null);
  const swallow = useRef(false);
  const [drag, setDrag] = useState<DragState | null>(null);
  const dragRef = useRef<DragState | null>(null);
  dragRef.current = drag;

  const stopScroll = useRef((e: TouchEvent) => e.preventDefault());
  const clear = useCallback(() => {
    const p = press.current;
    if (p?.timer) window.clearTimeout(p.timer);
    if (p?.armed) document.removeEventListener("touchmove", stopScroll.current);
    press.current = null;
    setDrag(null);
  }, []);
  useEffect(() => clear, [clear]);

  const begin = (p: Press) => {
    p.dragging = true;
    try {
      p.el.setPointerCapture(p.id);
    } catch {
      // The pointer is already gone: the drop then simply does not happen.
    }
    optsRef.current.onDragStart();
    setDrag({ key: p.key, groupKey: p.groupKey, title: optsRef.current.titleOf(p.key), over: null });
  };

  const move = (e: PointerEvent) => {
    const p = press.current;
    if (!p || e.pointerId !== p.id) return;
    const dist = Math.hypot(e.clientX - p.x, e.clientY - p.y);
    if (!p.dragging) {
      if (p.touch && !p.armed && dist > SLOP_TOUCH) return clear();
      if (dist <= (p.touch ? SLOP_TOUCH : SLOP_MOUSE)) return;
      begin(p);
    }
    if (ghost.current) ghost.current.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 8}px)`;
    // Near the top or bottom of the scroll area the list follows the finger.
    const scroller = p.el.closest<HTMLElement>("[data-scroll]");
    if (scroller) {
      const box = scroller.getBoundingClientRect();
      if (e.clientY < box.top + EDGE) scroller.scrollTop -= 12;
      else if (e.clientY > box.bottom - EDGE) scroller.scrollTop += 12;
    }
    const over = targetAt(e.clientX, e.clientY);
    setDrag((d) => (!d || sameTarget(d.over, over) ? d : { ...d, over }));
  };

  const up = (e: PointerEvent) => {
    const p = press.current;
    if (!p || e.pointerId !== p.id) return;
    const d = dragRef.current;
    const end = endOfPress(p, "up");
    swallow.current = end.swallowClick;
    if (end.drop) {
      const over = d?.over ?? targetAt(e.clientX, e.clientY);
      if (over) optsRef.current.onDrop(p.key, p.groupKey, over);
    }
    clear();
  };

  useEffect(() => {
    const cancel = (e: PointerEvent) => {
      const p = press.current;
      if (!p || e.pointerId !== p.id) return;
      swallow.current = endOfPress(p, "cancel").swallowClick;
      clear();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
    };
    // The handlers read everything through refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** Props for a row's element; `groupKey` says which group it sits in. */
  const gesture = (key: string, groupKey: string): HTMLAttributes<HTMLElement> => ({
    onPointerDown: (e) => {
      if (e.button !== 0 || (e.target as HTMLElement).closest("button, input")) return;
      if (!optsRef.current.canDrag(key)) return;
      clear();
      swallow.current = false;
      const touch = e.pointerType === "touch" || e.pointerType === "pen";
      const el = e.currentTarget;
      const p: Press = { key, groupKey, el, x: e.clientX, y: e.clientY, touch, id: e.pointerId, timer: null, armed: false, dragging: false };
      if (touch) {
        p.timer = window.setTimeout(() => {
          p.timer = null;
          p.armed = true;
          // Once the hold is recognised the finger must not scroll the list any more.
          document.addEventListener("touchmove", stopScroll.current, { passive: false });
          navigator.vibrate?.(10);
          optsRef.current.onLongPress(key, el);
        }, LONG_PRESS_MS);
      }
      press.current = p;
    },
    // The click that ends a drag or a long press opens nothing.
    onClickCapture: (e) => {
      if (!swallow.current) return;
      swallow.current = false;
      e.preventDefault();
      e.stopPropagation();
    },
  });

  return { gesture, drag, ghost };
}
