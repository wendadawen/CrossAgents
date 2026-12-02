// Drag bars between the list column, the main area and the panel (wide layout only): the width goes
// to --sidebar-width / --panel-width on the frame and is remembered per browser; a double click
// puts it back.
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { startWindowPointerDrag } from "../lib/pointerDrag";

export type Column = "sidebar" | "panel";

const DEFAULTS: Record<Column, number> = { sidebar: 280, panel: 480 };
const KEYS: Record<Column, string> = { sidebar: "crossagents.width.sidebar", panel: "crossagents.width.panel" };
const VARS: Record<Column, string> = { sidebar: "--sidebar-width", panel: "--panel-width" };

function read(col: Column): number | null {
  try {
    const n = Number(localStorage.getItem(KEYS[col]));
    return Number.isFinite(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}
function write(col: Column, v: number | null) {
  try {
    if (v === null) localStorage.removeItem(KEYS[col]);
    else localStorage.setItem(KEYS[col], String(Math.round(v)));
  } catch {
    // The width then lasts for this page only.
  }
}
export function clampWidth(col: Column, v: number, appWidth: number): number {
  const [lo, hi] = col === "sidebar" ? [200, 480] : [320, Math.max(320, appWidth * 0.6)];
  return Math.min(hi, Math.max(lo, v));
}

export function useColumnResize(frame: RefObject<HTMLElement | null>, enabled: boolean) {
  const [widths, setWidths] = useState<Record<Column, number | null>>(() => ({ sidebar: read("sidebar"), panel: read("panel") }));
  const stopDragRef = useRef<(() => void) | null>(null);

  useEffect(() => () => stopDragRef.current?.(), []);

  // Written to the frame, so the CSS defaults stay in tokens.css when nothing is stored.
  useEffect(() => {
    const el = frame.current;
    if (!el) return;
    for (const col of ["sidebar", "panel"] as const) {
      const w = enabled ? widths[col] : null;
      if (w === null) el.style.removeProperty(VARS[col]);
      else el.style.setProperty(VARS[col], `${w}px`);
    }
  }, [frame, enabled, widths]);

  const set = useCallback((col: Column, v: number | null) => {
    setWidths((w) => ({ ...w, [col]: v }));
    write(col, v);
  }, []);

  const onPointerDown = (col: Column) => (e: ReactPointerEvent<HTMLElement>) => {
    const el = frame.current;
    if (!el || e.button !== 0) return;
    e.preventDefault();
    stopDragRef.current?.();
    const box = el.getBoundingClientRect();
    let latest: number | null = null;
    stopDragRef.current = startWindowPointerDrag(
      (ev) => {
        const raw = col === "sidebar" ? ev.clientX - box.left : box.right - ev.clientX;
        latest = clampWidth(col, raw, box.width);
        el.style.setProperty(VARS[col], `${latest}px`);
      },
      (cancelled) => {
        stopDragRef.current = null;
        if (cancelled) {
          const prev = enabled ? widths[col] : null;
          if (prev === null) el.style.removeProperty(VARS[col]);
          else el.style.setProperty(VARS[col], `${prev}px`);
          return;
        }
        if (latest !== null) set(col, latest);
      },
    );
  };
  const onDoubleClick = (col: Column) => () => set(col, null);
  return { widths, defaults: DEFAULTS, onPointerDown, onDoubleClick };
}
