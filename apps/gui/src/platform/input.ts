import { useSyncExternalStore } from "react";

export type InputMode = "pointer" | "touch";

type Matcher = (query: string) => { matches: boolean } | undefined;

/** Touch-primary (`(pointer: coarse)`) or pointer. Safe where `matchMedia` is missing. */
export function readInputMode(matchMedia?: Matcher): InputMode {
  const query = matchMedia ?? (typeof window !== "undefined" ? window.matchMedia?.bind(window) : undefined);
  if (!query) return "pointer";
  try {
    return query("(pointer: coarse)")?.matches ? "touch" : "pointer";
  } catch {
    return "pointer";
  }
}

export function getInputMode(): InputMode {
  return readInputMode();
}

export function subscribeInputMode(fn: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
  let mql: MediaQueryList;
  try {
    mql = window.matchMedia("(pointer: coarse)");
  } catch {
    return () => {};
  }
  mql.addEventListener?.("change", fn);
  return () => mql.removeEventListener?.("change", fn);
}

export function useInputMode(): InputMode {
  return useSyncExternalStore(subscribeInputMode, getInputMode, () => "pointer");
}

/** Whether the OS requests reduced motion (`prefers-reduced-motion: reduce`). */
export function prefersReducedMotion(matchMedia?: Matcher): boolean {
  const query = matchMedia ?? (typeof window !== "undefined" ? window.matchMedia?.bind(window) : undefined);
  if (!query) return false;
  try {
    return Boolean(query("(prefers-reduced-motion: reduce)")?.matches);
  } catch {
    return false;
  }
}
