import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { startWindowPointerDrag } from "../../lib/pointerDrag";
import { clampRailWidth } from "./model";

export const RAIL_WIDTH_DEFAULT = 300;
const STORAGE_KEY = "ca.railWidth";
const CSS_VAR = "--rail-width";

function readStoredWidth(): number | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const n = Number(raw);
    return Number.isFinite(n) && n > 0 ? n : null;
  } catch {
    return null;
  }
}

function writeStoredWidth(v: number | null) {
  try {
    if (v === null) localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, String(Math.round(v)));
  } catch {
    // Width lasts for this session only if storage is unavailable.
  }
}

/** Manages persistent resizable `--rail-width` on the session pane via left-edge dragging. */
export function useRailWidth(pane: RefObject<HTMLElement | null>, enabled: boolean) {
  const [width, setWidth] = useState<number | null>(readStoredWidth);
  const stopDragRef = useRef<(() => void) | null>(null);

  useEffect(() => () => stopDragRef.current?.(), []);

  useEffect(() => {
    const el = pane.current;
    if (!el) return;
    if (!enabled || width === null) {
      el.style.removeProperty(CSS_VAR);
      return;
    }
    const update = () => {
      const clamped = clampRailWidth(width, el.getBoundingClientRect().width);
      el.style.setProperty(CSS_VAR, `${clamped}px`);
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, [pane, enabled, width]);

  const set = useCallback((v: number | null) => {
    setWidth(v);
    writeStoredWidth(v);
  }, []);

  const onPointerDown = (e: ReactPointerEvent<HTMLElement>) => {
    const el = pane.current;
    if (!el || e.button !== 0) return;
    e.preventDefault();
    stopDragRef.current?.();
    const box = el.getBoundingClientRect();
    stopDragRef.current = startWindowPointerDrag(
      (ev) => set(clampRailWidth(box.right - ev.clientX, box.width)),
      () => {
        stopDragRef.current = null;
      },
    );
  };

  const onDoubleClick = () => set(null);

  return { width: width ?? RAIL_WIDTH_DEFAULT, onPointerDown, onDoubleClick };
}
