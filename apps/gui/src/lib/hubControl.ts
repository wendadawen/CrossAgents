// The local hub as the desktop sees it (`bridge.hub`): one shared snapshot, polled while someone
// looks at it. Remote mode and a plain browser have no local hub to control: `local` is false.
import { useEffect, useSyncExternalStore } from "react";
import type { HubStatus } from "../bridge";
import { isRemoteRefusal } from "../features/settings/hubModel.ts";

export type HubSnapshot = {
  /** The last answer; kept while a later poll fails. */
  status?: HubStatus;
  /** There is a local hub to ask about: false in remote mode and outside the desktop. */
  local: boolean;
  error?: string;
  /** A start, stop or restart is under way. */
  busy?: "start" | "stop" | "restart";
};

const POLL_MS = 8000;
let snap: HubSnapshot = { local: !!window.crossagents?.hub };
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | undefined;

function set(next: Partial<HubSnapshot>) {
  snap = { ...snap, ...next };
  listeners.forEach((l) => l());
}

function failed(err: unknown) {
  const message = err instanceof Error ? err.message : String(err);
  set(isRemoteRefusal(message) ? { local: false, error: undefined } : { error: message });
}

export async function refreshHub(): Promise<void> {
  const hub = window.crossagents?.hub;
  if (!hub) return set({ local: false });
  try {
    set({ status: await hub.status(), local: true, error: undefined });
  } catch (err) {
    failed(err);
  }
}

async function act(busy: "start" | "stop" | "restart", run: () => Promise<HubStatus>) {
  if (snap.busy) return;
  set({ busy, error: undefined });
  try {
    set({ status: await run(), busy: undefined });
  } catch (err) {
    set({ busy: undefined });
    failed(err);
  }
}

export const startHub = () => act("start", () => window.crossagents!.hub!.start());
export const stopHub = (agents: boolean) => act("stop", () => window.crossagents!.hub!.stop(agents));
export const restartHub = () => act("restart", () => window.crossagents!.hub!.restart());

function subscribe(l: () => void) {
  listeners.add(l);
  if (listeners.size === 1) {
    void refreshHub();
    timer = setInterval(() => void refreshHub(), POLL_MS);
  }
  return () => {
    listeners.delete(l);
    if (listeners.size === 0) clearInterval(timer);
  };
}

export function useHubControl(): HubSnapshot {
  return useSyncExternalStore(subscribe, () => snap);
}

/** Re-asks as soon as the hub connection changes, instead of at the next poll. */
export function useRefreshOn(key: string) {
  useEffect(() => {
    void refreshHub();
  }, [key]);
}
