/** One connection's shared resource. Invalidations coalesce into one follow-up read. */
export class ResourceCache<T> {
  state: { data?: T; error?: string; loading: boolean } = { loading: true };
  private listeners = new Set<() => void>();
  private epoch = 0;
  private flight?: Promise<void>;
  private dirty = false;
  private readAt = 0;

  private load: () => Promise<T>;
  private maxAgeMs: number;
  private formatError: (err: unknown) => string;
  private mergeRefresh?: (current: T | undefined, incoming: T) => T;

  constructor(
    load: () => Promise<T>,
    maxAgeMs = 30_000,
    formatError: (err: unknown) => string = String,
  ) {
    this.load = load;
    this.maxAgeMs = maxAgeMs;
    this.formatError = formatError;
  }

  get subscriberCount(): number {
    return this.listeners.size;
  }

  setLoader(load: () => Promise<T>) {
    this.load = load;
  }

  /** Merge live fields against the current snapshot at HTTP commit time. */
  setRefreshMerge(merge: (current: T | undefined, incoming: T) => T) {
    this.mergeRefresh = merge;
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  snapshot = () => this.state;
  private emit() { this.listeners.forEach((listener) => listener()); }

  /** Populates data synchronously (e.g. from handshake `/v1/info`) without triggering a redundant read. */
  seed = (data: T) => {
    this.epoch++;
    this.flight = undefined;
    this.dirty = false;
    this.readAt = Date.now();
    this.state = { data, loading: false };
    this.emit();
  };

  /** Optimistically updates cached data in place while keeping SWR semantics intact. */
  patch = (updater: (current: T | undefined) => T | undefined) => {
    const next = updater(this.state.data);
    if (next === undefined || Object.is(next, this.state.data)) return;
    this.state = { data: next, loading: false };
    this.emit();
  };

  /** A different connection must never receive the old connection's response or list. */
  reset = () => {
    this.epoch++;
    this.flight = undefined;
    this.dirty = false;
    this.readAt = 0;
    this.state = { loading: true };
    this.emit();
  };

  /**
   * Transient disconnect or out-of-band staleness on the same hub: discards stale in-flight
   * reads and marks `readAt = 0` so the next `ensure()` revalidates while keeping rendered `data`.
   */
  invalidate = () => {
    this.epoch++;
    this.flight = undefined;
    this.dirty = false;
    this.readAt = 0;
    if (this.state.data === undefined && !this.state.loading) {
      this.state = { loading: true };
      this.emit();
    }
  };

  refresh = (): Promise<void> => {
    if (this.flight) {
      this.dirty = true;
      return this.flight;
    }
    const epoch = this.epoch;
    const load = this.load;
    this.flight = Promise.resolve().then(load).then(
      (data) => {
        if (epoch === this.epoch) {
          this.readAt = Date.now();
          this.state = { data: this.mergeRefresh ? this.mergeRefresh(this.state.data, data) : data, loading: false };
        }
      },
      (error) => {
        if (epoch === this.epoch) {
          this.state = { ...this.state, error: this.formatError(error), loading: false };
        }
      },
    ).then(() => {
      if (epoch !== this.epoch) return;
      this.flight = undefined;
      this.emit();
      if (this.dirty) {
        this.dirty = false;
        void this.refresh();
      }
    });
    return this.flight;
  };

  /** Mounts share the current request and keep a usable list when a page returns. */
  ensure = () => {
    if (
      !this.flight &&
      (this.state.data === undefined || this.readAt === 0 || Date.now() - this.readAt >= this.maxAgeMs)
    ) {
      void this.refresh();
    }
  };
}
