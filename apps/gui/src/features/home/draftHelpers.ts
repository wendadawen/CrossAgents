/**
 * Pure helpers for home draft restoration and initial chat delivery so React 19
 * StrictMode double-mounts remain idempotent and send failures never vanish silently.
 */

export function restoreDraftHeld<T>(
  kept: { held: T[] } | undefined,
  restore: (files: T[]) => void,
): number {
  if (!kept?.held.length) return 0;
  restore(kept.held);
  return kept.held.length;
}

export async function deliverInitialChat(opts: {
  send: () => Promise<void>;
  onSuccess: () => void;
  onFailure?: () => Promise<void> | void;
}): Promise<void> {
  try {
    await opts.send();
  } catch (err) {
    try {
      await opts.onFailure?.();
    } catch {
      // Preserve the original delivery failure when rollback fails.
    }
    throw err;
  }
  opts.onSuccess();
}
