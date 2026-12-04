import { useCallback, useSyncExternalStore } from "react";

export const CLOCK_TICK_MS = 1000;

export type ClockDocument = {
  readonly visibilityState: string;
  addEventListener: (type: "visibilitychange", listener: () => void) => void;
  removeEventListener: (type: "visibilitychange", listener: () => void) => void;
};

export type ClockDeps = {
  now?: () => number;
  setInterval?: (fn: () => void, ms: number) => ReturnType<typeof setInterval>;
  clearInterval?: (id: ReturnType<typeof setInterval>) => void;
  getDocument?: () => ClockDocument | undefined;
};

export type ClockStore = {
  subscribe: (listener: () => void) => () => void;
  getNow: () => number;
  subscriberCount: () => number;
  isRunning: () => boolean;
};

/**
 * Single shared 1-second tick store. Runs one interval only while at least one
 * subscriber is mounted and the document is visible; pauses when hidden and
 * ticks immediately upon returning to visible.
 */
export function createClockStore(deps: ClockDeps = {}): ClockStore {
  const readNow = deps.now ?? (() => Date.now());
  const startTimer = deps.setInterval ?? ((fn, ms) => globalThis.setInterval(fn, ms));
  const stopTimer = deps.clearInterval ?? ((id) => globalThis.clearInterval(id));
  const getDoc = deps.getDocument ?? (() => (typeof document !== "undefined" ? document : undefined));

  const listeners = new Set<() => void>();
  let currentNow = readNow();
  let timer: ReturnType<typeof setInterval> | undefined;
  let boundDoc: ClockDocument | undefined;

  const isVisible = () => {
    const doc = boundDoc ?? getDoc();
    return !doc || doc.visibilityState !== "hidden";
  };

  const emit = () => {
    for (const listener of [...listeners]) listener();
  };

  const tick = () => {
    currentNow = readNow();
    emit();
  };

  const stop = () => {
    if (timer === undefined) return;
    stopTimer(timer);
    timer = undefined;
  };

  const start = () => {
    if (timer !== undefined || listeners.size === 0 || !isVisible()) return;
    timer = startTimer(tick, CLOCK_TICK_MS);
  };

  const onVisibilityChange = () => {
    if (!isVisible()) {
      stop();
      return;
    }
    if (listeners.size > 0 && timer === undefined) {
      tick();
      start();
    }
  };

  const subscribe = (listener: () => void): (() => void) => {
    listeners.add(listener);
    if (listeners.size === 1) {
      currentNow = readNow();
      boundDoc = getDoc();
      boundDoc?.addEventListener("visibilitychange", onVisibilityChange);
      start();
    }
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) {
        stop();
        boundDoc?.removeEventListener("visibilitychange", onVisibilityChange);
        boundDoc = undefined;
      }
    };
  };

  return {
    subscribe,
    getNow: () => currentNow,
    subscriberCount: () => listeners.size,
    isRunning: () => timer !== undefined,
  };
}

const sharedClock = createClockStore();
const noopSubscribe = () => () => {};

/** Subscribes to the shared 1s clock (passes `enabled=false` to stay idle without subscribing). */
export function useClockTick(enabled = true): number {
  return useSyncExternalStore(
    enabled ? sharedClock.subscribe : noopSubscribe,
    sharedClock.getNow,
    sharedClock.getNow,
  );
}

/** Share the same clock but update a text consumer only when its formatted value changes. */
export function useClockText(select: (now: number) => string): string {
  const snapshot = useCallback(() => select(sharedClock.getNow()), [select]);
  return useSyncExternalStore(sharedClock.subscribe, snapshot, snapshot);
}
