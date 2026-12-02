// The drag bar on the left edge of a work group's side (「执行进度」, RunSide) where it sits beside
// the conversation: the width goes to --run-side-w on the pane and is remembered per browser; a
// double click puts it back. Written like app/useColumnResize.ts (the frame's columns), to be
// merged with it later.
import { useCallback, useEffect, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";

export const RUN_SIDE_DEFAULT = 300;
const KEY = "crossagents.width.runSide";
const VAR = "--run-side-w";

function read(): number | null {
  try {
    const n = Number(localStorage.getItem(KEY));
    return Number.isFinite(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}
function write(v: number | null) {
  try {
    if (v === null) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, String(Math.round(v)));
  } catch {
    // The width then lasts for this page only.
  }
}

/** Between 260px and 560px, and never more than half the pane, so the conversation keeps its room. */
export function clampRunSide(v: number, paneWidth: number): number {
  const hi = Math.max(260, Math.min(560, paneWidth * 0.5));
  return Math.min(hi, Math.max(260, v));
}

export function useRunSideResize(pane: RefObject<HTMLElement | null>, enabled: boolean) {
  const [width, setWidth] = useState<number | null>(read);

  useEffect(() => {
    const el = pane.current;
    if (!el) return;
    if (!enabled || width === null) el.style.removeProperty(VAR);
    else el.style.setProperty(VAR, `${clampRunSide(width, el.getBoundingClientRect().width)}px`);
  }, [pane, enabled, width]);

  const set = useCallback((v: number | null) => {
    setWidth(v);
    write(v);
  }, []);

  const onPointerDown = (e: ReactPointerEvent<HTMLElement>) => {
    const el = pane.current;
    if (!el || e.button !== 0) return;
    e.preventDefault();
    const box = el.getBoundingClientRect();
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => set(clampRunSide(box.right - ev.clientX, box.width));
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  const onDoubleClick = () => set(null);
  return { width, onPointerDown, onDoubleClick };
}
