import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { browserAvailable, isHtmlPath, openBrowserFile } from "../browser";
import type { FileScope, OpenFile } from "./model";

export type CurrentOpenFile = OpenFile & { nonce: number };

let current: CurrentOpenFile | null = null;
let nonce = 0;
const listeners = new Set<() => void>();
const changed = () => listeners.forEach((l) => l());

/** Open `.html` files in a browser tab when available, otherwise run `fallback`. */
export function openHtmlOrFallback(scope: FileScope, path: string, fallback: () => void) {
  if (isHtmlPath(path) && browserAvailable()) {
    void openBrowserFile(scope, path).catch(fallback);
    return;
  }
  fallback();
}

/**
 * Opens `path` (relative to the scope's workspace, or absolute inside it). An `.html` file opens
 * as a page in a browser tab when this window has one; where it cannot (no file, no browser),
 * the viewer shows it instead.
 */
export function openFile(target: OpenFile) {
  openHtmlOrFallback(target.scope, target.path, () => showFile(target));
}

function showFile(target: OpenFile) {
  current = { ...target, nonce: ++nonce };
  changed();
}

export function closeFile() {
  current = null;
  changed();
}

function subscribeCurrentFile(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getCurrentFileSnapshot(): CurrentOpenFile | null {
  return current;
}

export function useCurrentFile(): CurrentOpenFile | null {
  return useSyncExternalStore(subscribeCurrentFile, getCurrentFileSnapshot);
}

/** Show the copy notice briefly without interrupting the viewer. */
export function useCopyNotice() {
  const [visible, setVisible] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const show = (copy: boolean) => {
    clearTimeout(timer.current);
    setVisible(copy);
    if (copy) timer.current = setTimeout(() => setVisible(false), 5000);
  };
  return { visible, show };
}
