// The height of the bottom dock, dragged by the user and remembered per browser, and the drag that
// sets it. The list and panel widths are fixed now (280 / 480, styles/tokens.css); the bottom dock
// itself goes in round 4, and this file with it.

import { useSyncExternalStore, type PointerEvent as ReactPointerEvent } from "react";
import { startWindowPointerDrag } from "./pointerDrag";

const KEY = "crossagents.widths";
export const BOTTOM = { min: 120, initial: 280 };
export const MIN_MAIN_HEIGHT = 240;

const clamp = (v: number, lo: number, hi: number) => Math.round(Math.min(hi, Math.max(lo, v)));

let bottom: number = (() => {
  try {
    const w = JSON.parse(localStorage.getItem(KEY) ?? "null");
    return typeof w?.bottom === "number" ? Math.max(BOTTOM.min, Math.round(w.bottom)) : BOTTOM.initial;
  } catch {
    return BOTTOM.initial;
  }
})();
const listeners = new Set<() => void>();

export const setBottomHeight = (h: number) => {
  bottom = bottomFits(h, window.innerHeight);
  try {
    localStorage.setItem(KEY, JSON.stringify({ bottom }));
  } catch {
    // Not remembered; still applies for now.
  }
  listeners.forEach((l) => l());
};

const bottomFits = (h: number, innerHeight: number) => clamp(h, BOTTOM.min, Math.max(BOTTOM.min, innerHeight - MIN_MAIN_HEIGHT));

const subscribe = (l: () => void) => {
  listeners.add(l);
  window.addEventListener("resize", l);
  return () => {
    listeners.delete(l);
    window.removeEventListener("resize", l);
  };
};

/** The bottom dock's height in a window of the current size. */
export function useBottomHeight(): number {
  return useSyncExternalStore(subscribe, () => bottomFits(bottom, window.innerHeight));
}

/**
 * Dragging the dock's top edge below `below` pixels closes it on release, as in VS Code: `close`
 * runs and the dock keeps the size it had before the drag. While the release would close it,
 * `hint` is a class on the body, for the dock to fade.
 */
export type Collapse = { below: number; close: () => void; hint: string };

/** Collapse threshold: well under the minimum, so a drag to the minimum never closes. */
export const COLLAPSE = { bottom: 60 };

let stopBottomDrag: (() => void) | null = null;

/** Cancels any active bottom-dock pointer drag (e.g. on unmount). */
export function cancelBottomDrag() {
  stopBottomDrag?.();
}

/** Starts dragging the bottom dock's top edge: moving up makes it taller. */
export function dragBottom(e: ReactPointerEvent, height: number, collapse?: Collapse) {
  if (e.button !== 0) return;
  e.preventDefault();
  stopBottomDrag?.();
  const y0 = e.clientY;
  let doomed = false;
  stopBottomDrag = startWindowPointerDrag(
    (ev) => {
      const raw = height + y0 - ev.clientY;
      doomed = mark(collapse, raw);
      setBottomHeight(raw);
    },
    (cancelled) => {
      stopBottomDrag = null;
      if (cancelled) {
        if (collapse) document.body.classList.remove(collapse.hint);
        setBottomHeight(height);
        return;
      }
      finish(collapse, doomed, () => setBottomHeight(height));
    },
    "row-resizing",
  );
}

/** Whether a release at `raw` would close the dock; shows the hint while it would. */
function mark(collapse: Collapse | undefined, raw: number) {
  if (!collapse) return false;
  const doomed = raw < collapse.below;
  document.body.classList.toggle(collapse.hint, doomed);
  return doomed;
}

function finish(collapse: Collapse | undefined, doomed: boolean, restore: () => void) {
  if (!collapse) return;
  document.body.classList.remove(collapse.hint);
  if (!doomed) return;
  restore();
  collapse.close();
}
