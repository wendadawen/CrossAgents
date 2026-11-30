// Small string sets remembered per browser in localStorage: pinned conversations, folded groups,
// the order of projects. Each set is shared by every component that reads it and re-renders
// them when it changes.

import { useSyncExternalStore } from "react";

export function storedSet(key: string) {
  const listeners = new Set<() => void>();
  let value = new Set<string>();
  try {
    value = new Set(JSON.parse(localStorage.getItem(key) ?? "[]") as string[]);
  } catch {
    // Unreadable or unavailable storage: start empty.
  }
  return {
    replace(items: string[]) {
      value = new Set(items);
      try {
        localStorage.setItem(key, JSON.stringify(items));
      } catch {}
      listeners.forEach((l) => l());
    },
    use: () =>
      useSyncExternalStore(
        (l) => {
          listeners.add(l);
          return () => listeners.delete(l);
        },
        () => value,
      ),
    toggle(item: string) {
      value = new Set(value);
      if (value.has(item)) value.delete(item);
      else value.add(item);
      try {
        localStorage.setItem(key, JSON.stringify([...value]));
      } catch {
        // The choice then lasts for this page only.
      }
      listeners.forEach((l) => l());
    },
  };
}

/** Pinned rows. Keys: `s:<agent id>` for a conversation, `run:<id>` / `work:<id>` for a work group. */
const pins = storedSet("crossagents.pinned");
export const usePinned = pins.use;
export const togglePinned = pins.toggle;
/** Replaces the whole set (a demo scene pins its own rows). */
export const replacePinned = pins.replace;
export const pinKey = {
  session: (agentId: string) => "s:" + agentId,
  work: (workId: string) => "work:" + workId,
};
