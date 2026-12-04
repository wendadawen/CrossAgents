import { parentRouteOf } from "./routes.ts";

export type BackHandler = () => boolean | void;

const stack: Array<{ id: number; onBack: BackHandler }> = [];
let nextId = 0;

// One same-route browser entry represents the entire stack. Retire it before business
// navigation, so dismissing an overlay never leaves a second copy of a route behind.
const historyKey = "crossagentsOverlay";
let listening = false;
let retiring = false;
let armedHash: string | null = null;
let pendingRoute: { hash: string; replace: boolean } | null = null;

function isOverlayEntry() {
  return history.state?.[historyKey] === location.hash;
}

function armBrowserBack() {
  if (!stack.length || retiring) return;
  if (!isOverlayEntry()) history.pushState({ ...history.state, [historyKey]: location.hash }, "", location.href);
  armedHash = location.hash;
}

function syncBrowserBack() {
  if (stack.length) armBrowserBack();
  else if (isOverlayEntry() && !retiring) {
    retiring = true;
    history.back();
  }
}

function onBrowserBack(event: PopStateEvent) {
  if (retiring) {
    retiring = false;
    armedHash = null;
    const route = pendingRoute;
    pendingRoute = null;
    if (route && route.hash !== location.hash) {
      if (route.replace) location.replace(route.hash);
      else location.hash = route.hash;
    }
    queueMicrotask(syncBrowserBack);
    return;
  }
  if (event.state?.[historyKey] === location.hash) {
    if (!stack.length) syncBrowserBack();
    return;
  }
  if (stack.length && armedHash === location.hash) {
    armedHash = null;
    dismissTopOverlay();
    // React commits the close before rearming the entry for any remaining layer.
    window.setTimeout(syncBrowserBack, 0);
  }
}

function enableBrowserBack() {
  if (typeof window === "undefined") return;
  if (!listening) {
    listening = true;
    window.addEventListener("popstate", onBrowserBack);
    window.addEventListener("hashchange", () => { if (stack.length) armBrowserBack(); });
  }
  armBrowserBack();
}

/** Navigates only after retiring a temporary overlay entry. */
export function navigateWithBackStack(hash: string, replace: boolean): void {
  if (hash === location.hash) return;
  if (retiring || isOverlayEntry()) {
    pendingRoute = { hash, replace };
    if (!retiring) {
      retiring = true;
      history.back();
    }
  } else if (replace) location.replace(hash);
  else location.hash = hash;
}


/** Registers a LIFO back-button interceptor for overlays, sheets, and menus. */
export function registerBackHandler(onBack: BackHandler): () => void {
  const id = ++nextId;
  stack.push({ id, onBack });
  enableBrowserBack();
  return () => {
    const idx = stack.findIndex((entry) => entry.id === id);
    if (idx >= 0) stack.splice(idx, 1);
    if (typeof window !== "undefined") queueMicrotask(syncBrowserBack);
  };
}

/** Tests the identity on the single Back stack shared with platform navigation. */
export function isTopBackHandler(onBack: BackHandler): boolean {
  return stack.at(-1)?.onBack === onBack;
}

/** True while any modal, bottom sheet, drawer, or dropdown is actively intercepting Back. */
export function hasActiveBackOverlay(): boolean {
  return stack.length > 0;
}

/** Clears registered handlers (for pure unit tests). */
export function clearBackHandlers(): void {
  stack.length = 0;
}

/** Closes the topmost overlay (Esc on a covering panel); false when none took it. */
export function dismissTopOverlay(): boolean {
  for (let i = stack.length - 1; i >= 0; i--) {
    if (stack[i]?.onBack() !== false) return true;
  }
  return false;
}

/**
 * Handles a system/hardware back press: dismisses the topmost overlay first,
 * otherwise navigates hierarchically to the parent route. Returns false at `#/`.
 */
export function dispatchHardwareBack(
  currentRoute: readonly string[],
  replace: (...parts: string[]) => void,
): boolean {
  if (dismissTopOverlay()) return true;
  const parent = parentRouteOf(currentRoute);
  if (parent === null) return false;
  replace(...parent);
  return true;
}
