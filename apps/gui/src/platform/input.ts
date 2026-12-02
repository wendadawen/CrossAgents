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

/** Auto-focusing inputs on touch devices pops up the virtual keyboard unexpectedly. */
export function autoFocusAllowed(requested = true, input: InputMode = getInputMode()): boolean {
  return requested && input !== "touch";
}

/** Reactive autoFocus gate for components: false on coarse-pointer (touch) devices. */
export function useAutoFocus(requested = true): boolean {
  return autoFocusAllowed(requested, useInputMode());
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

/** Whether the OS prefers dark mode (`prefers-color-scheme: dark`). */
export function prefersDark(matchMedia?: Matcher): boolean {
  const query = matchMedia ?? (typeof window !== "undefined" ? window.matchMedia?.bind(window) : undefined);
  if (!query) return false;
  try {
    return Boolean(query("(prefers-color-scheme: dark)")?.matches);
  } catch {
    return false;
  }
}

/** Subscribes to OS color-scheme changes (`prefers-color-scheme: dark`). */
export function subscribeDarkScheme(onChange: (dark: boolean) => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
  let mql: MediaQueryList;
  try {
    mql = window.matchMedia("(prefers-color-scheme: dark)");
  } catch {
    return () => {};
  }
  const listener = (event: MediaQueryListEvent) => onChange(event.matches);
  mql.addEventListener?.("change", listener);
  return () => mql.removeEventListener?.("change", listener);
}

/** Whether the renderer runs on macOS (for shortcut glyph formatting). */
export function isApplePlatform(
  userAgent = typeof navigator !== "undefined" ? navigator.userAgent : "",
): boolean {
  return /Macintosh|Mac OS X/i.test(userAgent);
}
