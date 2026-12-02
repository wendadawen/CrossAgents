import { useSyncExternalStore } from "react";
import type { FileScope } from "../api";

export type OpenFile = { scope: FileScope; path: string; line?: number; endLine?: number };
export type CurrentOpenFile = OpenFile & { nonce: number };

let current: CurrentOpenFile | null = null;
let nonce = 0;
const listeners = new Set<() => void>();
const changed = () => listeners.forEach((l) => l());

type FileOpener = (target: OpenFile, show: () => void) => void;
let customOpener: FileOpener | null = null;

export function registerFileOpener(opener: FileOpener) {
  customOpener = opener;
}

export function showFile(target: OpenFile) {
  current = { ...target, nonce: ++nonce };
  changed();
}

export function openFile(target: OpenFile, fallback?: () => void) {
  const show = fallback ?? (() => showFile(target));
  if (customOpener) customOpener(target, show);
  else show();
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
