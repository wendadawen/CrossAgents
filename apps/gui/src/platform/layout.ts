import { useSyncExternalStore } from "react";
import { BP_NARROW, BP_OVERLAY_PANEL } from "./breakpoints.ts";

export type Layout = "wide" | "medium" | "narrow";

/** The layout tier for a shell width: ≥ 1180 wide, 720–1179 medium, < 720 narrow. */
export function layoutForWidth(width: number): Layout {
  if (width < BP_NARROW) return "narrow";
  if (width < BP_OVERLAY_PANEL) return "medium";
  return "wide";
}

type ObserverLike = { observe(el: Element): void; disconnect(): void };
type ObserverFactory = (onWidth: (width: number) => void) => ObserverLike | null;

let root: Element | null = null;
let observer: ObserverLike | null = null;
let shellWidth: number | null = null;
let current: Layout = layoutForWidth(windowWidth());
const listeners = new Set<() => void>();
let windowListening = false;

function windowWidth(): number {
  return typeof window === "undefined" ? 1440 : window.innerWidth;
}

function defaultObserver(onWidth: (width: number) => void): ObserverLike | null {
  if (typeof ResizeObserver === "undefined") return null;
  return new ResizeObserver((entries) => {
    const entry = entries[entries.length - 1];
    if (entry) onWidth(entry.contentRect.width);
  });
}

let makeObserver: ObserverFactory = defaultObserver;

function update(width: number): void {
  const next = layoutForWidth(width);
  if (next === current) return;
  current = next;
  for (const fn of [...listeners]) fn();
}

function onWindowResize(): void {
  if (shellWidth === null) update(windowWidth());
}

/**
 * The shell hands its root element over here (a ref callback: `ref={registerShellRoot}`); `null`
 * on unmount. Until a root is registered the tier follows the window width.
 */
export function registerShellRoot(el: Element | null): void {
  if (el === root) return;
  observer?.disconnect();
  observer = null;
  root = el;
  if (!el) {
    shellWidth = null;
    update(windowWidth());
    return;
  }
  const rect = (el as HTMLElement).getBoundingClientRect?.();
  if (rect && rect.width > 0) {
    shellWidth = rect.width;
    update(rect.width);
  }
  observer = makeObserver((width) => {
    shellWidth = width;
    update(width);
  });
  observer?.observe(el);
}

export function getLayout(): Layout {
  return current;
}

export function subscribeLayout(fn: () => void): () => void {
  listeners.add(fn);
  if (!windowListening && typeof window !== "undefined") {
    windowListening = true;
    window.addEventListener("resize", onWindowResize);
  }
  return () => {
    listeners.delete(fn);
    if (listeners.size === 0 && windowListening && typeof window !== "undefined") {
      windowListening = false;
      window.removeEventListener("resize", onWindowResize);
    }
  };
}

export function useLayout(): Layout {
  return useSyncExternalStore(subscribeLayout, getLayout, getLayout);
}

/** Test seam: reset module state and swap the observer. */
export function resetLayoutForTest(factory?: ObserverFactory, width = 1440): void {
  observer?.disconnect();
  observer = null;
  root = null;
  shellWidth = null;
  listeners.clear();
  makeObserver = factory ?? defaultObserver;
  current = layoutForWidth(width);
}
