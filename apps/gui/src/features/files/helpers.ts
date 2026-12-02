/** Pure helpers for POSIX/Windows path splitting, sequence-guarded fetches, and retryable loaders. */

export function splitFilePath(path: string): string[] {
  return path.split(/[\\/]/).filter(Boolean);
}

/** Epoch + per-key sequence guard so stale async directory/file responses are dropped. */
export function createKeyedSeqGuard() {
  let epoch = 0;
  const seqs = new Map<string, number>();
  return {
    resetEpoch() {
      epoch += 1;
      seqs.clear();
      return epoch;
    },
    next(key: string) {
      const seq = (seqs.get(key) ?? 0) + 1;
      seqs.set(key, seq);
      return { epoch, seq };
    },
    isCurrent(token: { epoch: number; seq: number }, key: string) {
      return epoch === token.epoch && seqs.get(key) === token.seq;
    },
  };
}

/** Caches successful async loads while clearing in-flight state on failure so callers retry. */
export function createRetryingLoader<T>(fetcher: () => Promise<T>, normalize: (raw: T) => T = (v) => v) {
  let cached: T | null = null;
  let inFlight: Promise<T> | null = null;
  return {
    load(fallback: T): Promise<T> {
      if (cached !== null) return Promise.resolve(cached);
      if (!inFlight) {
        inFlight = fetcher()
          .then((raw) => {
            cached = normalize(raw);
            return cached;
          })
          .catch(() => fallback)
          .finally(() => {
            inFlight = null;
          });
      }
      return inFlight;
    },
    getCached: () => cached,
  };
}
