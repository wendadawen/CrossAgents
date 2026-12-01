import { useSyncExternalStore } from "react";

const subscribers = new Map<string, (listener: () => void) => () => void>();

function subscribeMedia(query: string): (listener: () => void) => () => void {
  let sub = subscribers.get(query);
  if (!sub) {
    sub = (listener) => {
      const m = matchMedia(query);
      m.addEventListener("change", listener);
      return () => m.removeEventListener("change", listener);
    };
    subscribers.set(query, sub);
  }
  return sub;
}

/** Whether a media query matches, kept current. */
export function useMedia(query: string): boolean {
  return useSyncExternalStore(subscribeMedia(query), () => matchMedia(query).matches);
}
