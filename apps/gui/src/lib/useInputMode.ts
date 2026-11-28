import { useEffect, useState } from "react";
import { isCoarsePointer } from "./inputMode";

/** Synchronous touch-primary check for focus/IME suppression and overlay behavior. */
export function isTouchPrimary(): boolean {
  return isCoarsePointer();
}

/** Subscribes to `(pointer: coarse)` so touch vs desktop controls adapt dynamically. */
export function useIsTouch(): boolean {
  const [touch, setTouch] = useState(() => isCoarsePointer());

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    let mql: MediaQueryList;
    try {
      mql = window.matchMedia("(pointer: coarse)");
    } catch {
      return;
    }
    setTouch(Boolean(mql.matches));
    const onChange = (e: MediaQueryListEvent) => setTouch(Boolean(e.matches));
    if (typeof mql.addEventListener === "function") {
      mql.addEventListener("change", onChange);
      return () => mql.removeEventListener("change", onChange);
    }
    const legacy = mql as MediaQueryList & {
      addListener?: (cb: (e: MediaQueryListEvent) => void) => void;
      removeListener?: (cb: (e: MediaQueryListEvent) => void) => void;
    };
    legacy.addListener?.(onChange);
    return () => legacy.removeListener?.(onChange);
  }, []);

  return touch;
}
