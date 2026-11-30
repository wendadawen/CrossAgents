import { parentRouteOf } from "./routes.ts";

export type BackHandler = () => boolean | void;

const stack: Array<{ id: number; onBack: BackHandler }> = [];
let nextId = 0;

/** Registers a LIFO back-button interceptor for overlays, sheets, and menus. */
export function registerBackHandler(onBack: BackHandler): () => void {
  const id = ++nextId;
  stack.push({ id, onBack });
  return () => {
    const idx = stack.findIndex((entry) => entry.id === id);
    if (idx >= 0) stack.splice(idx, 1);
  };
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
  for (let i = stack.length - 1; i >= 0; i--) {
    const handled = stack[i]?.onBack();
    if (handled !== false) return true;
  }
  const parent = parentRouteOf(currentRoute);
  if (parent === null) return false;
  replace(...parent);
  return true;
}
