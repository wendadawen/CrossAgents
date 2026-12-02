// Right info rail visibility state, persisted per device (视图 → 信息栏, Ctrl+I).

import { useSyncExternalStore } from "react";

const HIDDEN_KEY = "crossagents.railHidden";
const listeners = new Set<() => void>();

function read<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null") ?? fallback;
  } catch {
    return fallback;
  }
}

function write(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Then it lasts for this page only.
  }
}

let rail = {
  hidden: read<boolean>(HIDDEN_KEY, false),
};

function update(next: typeof rail) {
  rail = next;
  write(HIDDEN_KEY, rail.hidden);
  listeners.forEach((l) => l());
}

export const toggleRail = () => update({ ...rail, hidden: !rail.hidden });

function subscribeRail(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getRailSnapshot() {
  return rail;
}

export const useRail = () => useSyncExternalStore(subscribeRail, getRailSnapshot);

/** A conversation at least this wide has room for the rail beside it. */
export const RAIL_ROOM = 1060;

/**
 * A run's rail carries what the person otherwise has to go looking for — its tasks, who took
 * part, the plan, the policy — so it stays beside the conversation as long as the conversation
 * keeps its own room; narrower than this, it becomes a drawer the header opens.
 */
export const SIDE_ROOM = 820;
