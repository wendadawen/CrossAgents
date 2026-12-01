import { useCallback, useEffect, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { RUN_SIDE_DEFAULT } from "../../views/useRailResize";
import { clampRailWidth } from "./model";

export const RAIL_WIDTH_DEFAULT = RUN_SIDE_DEFAULT;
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

/** Manages persistent resizable `--rail-width` on `.pane.with-rail` via left-edge dragging. */
export function useRailWidth(pane: RefObject<HTMLElement | null>, enabled: boolean) {
  const [width, setWidth] = useState<number | null>(readStoredWidth);

  useEffect(() => {
    const el = pane.current;
    if (!el) return;
    if (!enabled || width === null) {
      el.style.removeProperty(CSS_VAR);
      return;
    }
    const clamped = clampRailWidth(width, el.getBoundingClientRect().width);
    el.style.setProperty(CSS_VAR, `${clamped}px`);
  }, [pane, enabled, width]);

  const set = useCallback((v: number | null) => {
    setWidth(v);
    writeStoredWidth(v);
  }, []);

  const onPointerDown = (e: ReactPointerEvent<HTMLElement>) => {
    const el = pane.current;
    if (!el || e.button !== 0) return;
    e.preventDefault();
    const box = el.getBoundingClientRect();
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => set(clampRailWidth(box.right - ev.clientX, box.width));
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const onDoubleClick = () => set(null);

  return { width: width ?? RAIL_WIDTH_DEFAULT, onPointerDown, onDoubleClick };
}
