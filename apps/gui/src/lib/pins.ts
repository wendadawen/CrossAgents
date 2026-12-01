// Small string sets remembered per browser in localStorage: pinned conversations, folded groups,
// the order of projects. Each set is shared by every component that reads it and re-renders
// them when it changes.

import { useSyncExternalStore } from "react";
import { registerHostScoped, scopedStorageKey } from "./hostScope.ts";

export function storedSet(key: string) {
  const listeners = new Set<() => void>();
  const read = (): Set<string> => {
    try {
      const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(scopedStorageKey(key));
      return new Set(JSON.parse(raw ?? "[]") as string[]);
    } catch {
      // Unreadable or unavailable storage: start empty.
      return new Set<string>();
    }
  };
  let value = read();
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  };
  const getSnapshot = () => value;

  registerHostScoped({
    onSwitch: () => {
      value = read();
      listeners.forEach((l) => l());
    },
    onRemoved: (hostId) => {
      try {
        localStorage.removeItem(scopedStorageKey(key, hostId));
      } catch {
        // Ignore storage cleanup errors.
      }
    },
  });

  return {
    replace(items: string[]) {
      value = new Set(items);
      try {
        localStorage.setItem(scopedStorageKey(key), JSON.stringify(items));
      } catch {}
      listeners.forEach((l) => l());
    },
    use: () => useSyncExternalStore(subscribe, getSnapshot),
    toggle(item: string) {
      value = new Set(value);
      if (value.has(item)) value.delete(item);
      else value.add(item);
      try {
        localStorage.setItem(scopedStorageKey(key), JSON.stringify([...value]));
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
