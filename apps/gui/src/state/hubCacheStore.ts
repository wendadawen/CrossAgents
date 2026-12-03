// Shared SWR hub cache registry, plugin catalog cache, and view-local `useHubData` hook.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api, errorText } from "../api.ts";
import { hubEventBus, onHubEvent, type HubEvent } from "../hubEvents.ts";
import { catalogEvent } from "../lib/catalogEvents.ts";
import { HubCacheRegistry, type HubCacheEntryOptions } from "../lib/hubCache.ts";
import { ResourceCache } from "../lib/resourceCache.ts";

export type Loaded<T> = { data?: T; error?: string; loading: boolean; reload: () => void };

export type SharedResourceOptions = HubCacheEntryOptions & { enabled?: boolean; canLoad?: () => boolean; debounceMs?: number };

export const HUB_KEYS = {
  info: "hubInfo",
  agents: "agents",
  works: "works",
  questions: "questions",
  quota: "quota",
  network: "network",
} as const;

type ResourceSnapshot<T> = { data?: T; error?: string; loading: boolean };
const EMPTY_SNAPSHOT: ResourceSnapshot<never> = { loading: false };
const emptySnapshot = <T,>(): ResourceSnapshot<T> => EMPTY_SNAPSHOT;
const NOOP_SUBSCRIBE = () => () => {};
const NOOP_RELOAD = () => {};

type ActiveWatch = {
  relevant: (event: HubEvent) => boolean;
  canLoad: () => boolean;
  debounceMs?: number;
};

const hubCache = new HubCacheRegistry({ formatError: errorText });
const activeWatchers = new Map<string, Set<ActiveWatch>>();
const fallbackPredicates = new Map<string, (event: HubEvent) => boolean>();

export function onHubReset(listener: () => void): () => void {
  return hubCache.onReset(listener);
}

onHubReset(() => {
  hubEventBus.resetSeq();
});

export function peekHubResource<T>(key: string): T | undefined {
  return hubCache.peek<T>(key)?.snapshot().data;
}

export function patchHubResource<T>(key: string, updater: (current: T | undefined) => T | undefined): void {
  hubCache.peek<T>(key)?.patch(updater);
}

onHubEvent((event) => {
  for (const key of fallbackPredicates.keys()) {
    const entry = hubCache.peek(key);
    if (!entry) continue;
    const watchers = activeWatchers.get(key);
    if (watchers && watchers.size > 0) {
      let matched = false;
      let canRefresh = false;
      let debounceMs: number | undefined;
      for (const watch of watchers) {
        if (!watch.relevant(event)) continue;
        matched = true;
        if (watch.canLoad()) {
          canRefresh = true;
          if (watch.debounceMs !== undefined) {
            debounceMs = debounceMs === undefined ? watch.debounceMs : Math.min(debounceMs, watch.debounceMs);
          }
        }
      }
      if (!matched) continue;
      if (canRefresh && entry.subscriberCount > 0 && hubEventBus.getStatus() === "connected") {
        hubCache.scheduleRefresh(key, debounceMs);
      } else {
        hubCache.invalidate(key);
      }
    } else if (fallbackPredicates.get(key)?.(event)) {
      hubCache.invalidate(key);
    }
  }
});

const pluginCatalog = new ResourceCache(() => api.listPlugins().then((r) => r.plugins), 30_000, errorText);
let pluginRefresh: ReturnType<typeof setTimeout> | undefined;

function clearPluginRefresh() {
  clearTimeout(pluginRefresh);
  pluginRefresh = undefined;
}

function schedulePlugins() {
  if (hubEventBus.getStatus() !== "connected") return;
  // Coalesce a burst without starving refreshes under a continuous quota event stream.
  if (pluginRefresh !== undefined) return;
  pluginRefresh = setTimeout(() => {
    pluginRefresh = undefined;
    if (hubEventBus.getStatus() === "connected") void pluginCatalog.refresh();
  }, 250);
}

onHubEvent((event) => {
  const change = catalogEvent(event.type);
  if (change) {
    if (change === "reset") pluginCatalog.invalidate();
    schedulePlugins();
  }
});

// First usable connection has no event burst to debounce. Start immediately; mounts
// join this read, and reconnect/identity resets have already discarded the old list.
hubEventBus.onStatus(() => {
  if (hubEventBus.getStatus() === "connected") pluginCatalog.ensure();
});

const refreshPlugins = () => (hubEventBus.getStatus() === "connected" ? pluginCatalog.refresh() : Promise.resolve());

export function refreshHubResource(key: string): Promise<void> {
  if (hubEventBus.getStatus() !== "connected") return Promise.resolve();
  return hubCache.refresh(key);
}

export function prefetchHubResource<T>(
  key: string,
  load: () => Promise<T>,
  relevant: (event: HubEvent) => boolean,
  options?: { maxAgeMs?: number; pinned?: boolean; canLoad?: () => boolean; debounceMs?: number },
): void {
  fallbackPredicates.set(key, relevant);
  if (hubEventBus.getStatus() !== "connected" || options?.canLoad?.() === false) return;
  hubCache.ensure(key, load, { maxAgeMs: options?.maxAgeMs, pinned: options?.pinned });
}

/**
 * Reads a keyed resource from the shared SWR hub cache, keeping stale data visible across remounts
 * and brief reconnects while revalidating in the background and on matching hub events.
 */
export function useSharedHubResource<T>(
  key: string | null | undefined,
  load: () => Promise<T>,
  relevant: (event: HubEvent) => boolean,
  options?: SharedResourceOptions,
): Loaded<T> {
  const enabled = options?.enabled !== false && Boolean(key);
  const relevantRef = useRef(relevant);
  relevantRef.current = relevant;
  const canLoadRef = useRef(options?.canLoad);
  canLoadRef.current = options?.canLoad;

  const cache = enabled && key
    ? hubCache.getOrCreate<T>(key, load, {
        maxAgeMs: options?.maxAgeMs,
        pinned: options?.pinned,
      })
    : undefined;

  const state = useSyncExternalStore<ResourceSnapshot<T>>(
    cache ? cache.subscribe : NOOP_SUBSCRIBE,
    cache ? cache.snapshot : emptySnapshot,
  );

  useEffect(() => {
    if (!enabled || !key || !cache) return;
    fallbackPredicates.set(key, (e) => relevantRef.current(e));
    const watch: ActiveWatch = {
      relevant: (e) => relevantRef.current(e),
      canLoad: () => canLoadRef.current?.() !== false,
      debounceMs: options?.debounceMs,
    };
    let set = activeWatchers.get(key);
    if (!set) {
      set = new Set();
      activeWatchers.set(key, set);
    }
    set.add(watch);
    const tryEnsure = () => {
      if (hubEventBus.getStatus() === "connected" && canLoadRef.current?.() !== false) {
        cache.ensure();
      }
    };
    tryEnsure();
    let prev = hubEventBus.getStatus();
    const offStatus = hubEventBus.onStatus(() => {
      const now = hubEventBus.getStatus();
      if (now === "connected" && prev !== "connected") tryEnsure();
      prev = now;
    });
    return () => {
      offStatus();
      set.delete(watch);
      if (set.size === 0) activeWatchers.delete(key);
    };
  }, [enabled, key, cache, options?.debounceMs]);

  const reload = useCallback(() => {
    if (!enabled || !key || hubEventBus.getStatus() !== "connected" || canLoadRef.current?.() === false) return;
    void hubCache.refresh(key);
  }, [enabled, key]);

  if (!enabled) {
    return { data: undefined, error: undefined, loading: false, reload: NOOP_RELOAD };
  }
  return { ...state, reload };
}

/**
 * Loads a view-local resource, then re-loads it (debounced) whenever `relevant` accepts an event
 * and whenever the event stream (re)connects. Preserves rendered data across brief reconnects.
 */
export function useHubData<T>(
  load: () => Promise<T>,
  deps: unknown[],
  relevant: (event: HubEvent) => boolean,
  canLoad?: () => boolean,
): Loaded<T> {
  const [state, setState] = useState<{ data?: T; error?: string; loading: boolean }>({ loading: true });
  const relevantRef = useRef(relevant);
  relevantRef.current = relevant;
  const canLoadRef = useRef(canLoad);
  canLoadRef.current = canLoad;
  // Requests are numbered; a response is applied unless a newer one already was. (Dropping
  // every response but the latest starves the view while events keep arriving.)
  const generation = useRef(0);
  const applied = useRef(0);

  const reload = useCallback(() => {
    if (hubEventBus.getStatus() !== "connected" || canLoadRef.current?.() === false) return;
    const mine = ++generation.current;
    const epoch = hubEventBus.getEpoch();
    const fresh = () =>
      hubEventBus.getStatus() === "connected" &&
      epoch === hubEventBus.getEpoch() &&
      mine > applied.current &&
      ((applied.current = mine), true);
    load().then(
      (data) => fresh() && setState({ data, loading: false }),
      (err) => fresh() && setState((s) => ({ data: s.data, error: errorText(err), loading: false })),
    );
  }, deps);

  useEffect(() => {
    // Responses to requests made for the previous `deps` no longer apply.
    applied.current = generation.current;
    // Keep stale data rendered while revalidating on the same hub; only onHubReset blanks.
    setState((s) => (s.data !== undefined ? { data: s.data, loading: true } : { loading: true }));
    reload();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let deadline: number | undefined;
    const clearPending = () => {
      clearTimeout(timer);
      timer = undefined;
      deadline = undefined;
    };
    const schedule = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
      const now = Date.now();
      if (deadline === undefined) deadline = now + 400;
      const remaining = deadline - now;
      if (remaining <= 0) {
        deadline = undefined;
        reload();
        return;
      }
      timer = setTimeout(() => {
        clearPending();
        reload();
      }, Math.min(250, remaining));
    };
    const offEvent = onHubEvent((e) => relevantRef.current(e) && schedule());
    const offReset = onHubReset(() => {
      clearPending();
      applied.current = generation.current;
      setState({ loading: true });
    });
    let prev = hubEventBus.getStatus();
    const offStatus = hubEventBus.onStatus(() => {
      const now = hubEventBus.getStatus();
      if (now !== "connected") {
        clearPending();
        applied.current = generation.current;
        // Keep rendered data across transient mobile disconnects; onHubReset wipes on hub switch.
        setState((s) => (s.data !== undefined ? s : { loading: true }));
      }
      if (now === "connected" && prev !== "connected") schedule();
      prev = now;
    });
    return () => {
      clearTimeout(timer);
      offEvent();
      offReset();
      offStatus();
    };
  }, [reload]);

  return { ...state, reload };
}

/** Internal store handle shared with hub lifecycle & plugin install jobs. */
export const hubStore = {
  cache: hubCache,
  plugins: pluginCatalog,
  fallbackPredicates,
  schedulePlugins,
  clearPluginRefresh,
  refreshPlugins,
};
