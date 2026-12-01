import { ResourceCache } from "./resourceCache.ts";

export type HubCacheEntryOptions = {
  maxAgeMs?: number;
  pinned?: boolean;
};

export type HubCacheOptions = {
  maxEntries?: number;
  defaultMaxAgeMs?: number;
  formatError?: (err: unknown) => string;
};

type CacheEntry = {
  cache: ResourceCache<unknown>;
  pinned: boolean;
};

/**
 * Shared SWR cache registry scoped to a single Hub connection session.
 * Entries preserve stale data across remounts and brief reconnects, and reset completely on Hub switch.
 */
export class HubCacheRegistry {
  private readonly maxEntries: number;
  private readonly defaultMaxAgeMs: number;
  private readonly formatError: (err: unknown) => string;
  private readonly entries = new Map<string, CacheEntry>();
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly deadlines = new Map<string, number>();
  private readonly resetHooks = new Set<() => void>();

  constructor(options: HubCacheOptions = {}) {
    this.maxEntries = options.maxEntries ?? 128;
    this.defaultMaxAgeMs = options.defaultMaxAgeMs ?? 30_000;
    this.formatError = options.formatError ?? String;
  }

  get size(): number {
    return this.entries.size;
  }

  peek<T>(key: string): ResourceCache<T> | undefined {
    return this.entries.get(key)?.cache as ResourceCache<T> | undefined;
  }

  getOrCreate<T>(
    key: string,
    load: () => Promise<T>,
    options: HubCacheEntryOptions = {},
  ): ResourceCache<T> {
    const existing = this.entries.get(key);
    if (existing) {
      // Touch for LRU order without dropping active subscribers.
      this.entries.delete(key);
      this.entries.set(key, existing);
      existing.cache.setLoader(load as () => Promise<unknown>);
      if (options.pinned) existing.pinned = true;
      return existing.cache as ResourceCache<T>;
    }
    const cache = new ResourceCache<T>(
      load,
      options.maxAgeMs ?? this.defaultMaxAgeMs,
      this.formatError,
    );
    this.entries.set(key, {
      cache: cache as ResourceCache<unknown>,
      pinned: Boolean(options.pinned),
    });
    this.evictIfNeeded(key);
    return cache;
  }

  ensure<T>(
    key: string,
    load: () => Promise<T>,
    options: HubCacheEntryOptions = {},
  ): ResourceCache<T> {
    const cache = this.getOrCreate(key, load, options);
    cache.ensure();
    return cache;
  }

  seed<T>(
    key: string,
    data: T,
    fallbackLoad?: () => Promise<T>,
    options: HubCacheEntryOptions = {},
  ): ResourceCache<T> {
    const existing = this.entries.get(key);
    const cache = existing
      ? (existing.cache as ResourceCache<T>)
      : this.getOrCreate(key, fallbackLoad ?? (() => Promise.resolve(data)), options);
    if (options.pinned && this.entries.has(key)) {
      this.entries.get(key)!.pinned = true;
    }
    cache.seed(data);
    return cache;
  }

  refresh(key: string): Promise<void> {
    this.clearTimer(key);
    const entry = this.entries.get(key);
    return entry ? entry.cache.refresh() : Promise.resolve();
  }

  scheduleRefresh(key: string, debounceMs = 250, maxWaitMs = 400): void {
    const entry = this.entries.get(key);
    if (!entry) return;
    if (debounceMs <= 0) {
      this.clearTimer(key);
      void entry.cache.refresh();
      return;
    }
    const existing = this.timers.get(key);
    if (existing !== undefined) {
      clearTimeout(existing);
      this.timers.delete(key);
    }
    const now = Date.now();
    const cap = Math.max(debounceMs, maxWaitMs);
    let deadline = this.deadlines.get(key);
    if (deadline === undefined) {
      deadline = now + cap;
      this.deadlines.set(key, deadline);
    }
    const remaining = deadline - now;
    if (remaining <= 0) {
      this.deadlines.delete(key);
      void entry.cache.refresh();
      return;
    }
    const delay = Math.min(debounceMs, remaining);
    const timer = setTimeout(() => {
      this.timers.delete(key);
      this.deadlines.delete(key);
      const current = this.entries.get(key);
      if (current) void current.cache.refresh();
    }, delay);
    this.timers.set(key, timer);
  }

  invalidate(key: string): void {
    this.clearTimer(key);
    this.entries.get(key)?.cache.invalidate();
  }

  invalidateAll(): void {
    this.clearAllTimers();
    for (const entry of this.entries.values()) {
      entry.cache.invalidate();
    }
  }

  resetAll(): void {
    this.clearAllTimers();
    for (const [key, entry] of [...this.entries.entries()]) {
      entry.cache.reset();
      if (!entry.pinned && entry.cache.subscriberCount === 0) {
        this.entries.delete(key);
      }
    }
    for (const hook of [...this.resetHooks]) {
      try {
        hook();
      } catch {
        // Keep other reset hooks resilient.
      }
    }
  }

  onReset(listener: () => void): () => void {
    this.resetHooks.add(listener);
    return () => {
      this.resetHooks.delete(listener);
    };
  }

  private clearTimer(key: string): void {
    const timer = this.timers.get(key);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.timers.delete(key);
    }
    this.deadlines.delete(key);
  }

  private clearAllTimers(): void {
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.deadlines.clear();
  }

  private evictIfNeeded(protectKey?: string): void {
    while (this.entries.size > this.maxEntries) {
      let evicted = false;
      for (const [key, entry] of this.entries.entries()) {
        if (key === protectKey || entry.pinned || entry.cache.subscriberCount > 0) continue;
        this.clearTimer(key);
        this.entries.delete(key);
        evicted = true;
        break;
      }
      if (!evicted) break;
    }
  }
}
