// Per-session scroll position memory so switching A -> B -> A preserves exact reading position.
// Pure in-memory LRU (zero React/DOM imports) so logic is unit-tested directly under `node --test`.

export type SavedScroll = {
  scrollTop: number;
  stick: boolean;
  /** Topmost visible timeline entry key when scrolled up, for resilient restoration. */
  anchorId?: string;
  /** Offset of the anchor's top edge relative to the scroll container's top edge. */
  anchorOffset?: number;
};

const MAX_SESSIONS = 100;
const savedBySession = new Map<string, SavedScroll>();

export function saveSessionScroll(sessionId: string, state: SavedScroll): void {
  if (!sessionId) return;
  savedBySession.delete(sessionId);
  savedBySession.set(sessionId, { ...state });
  if (savedBySession.size > MAX_SESSIONS) {
    const oldest = savedBySession.keys().next().value;
    if (oldest !== undefined) savedBySession.delete(oldest);
  }
}

export function loadSessionScroll(sessionId: string): SavedScroll | undefined {
  if (!sessionId) return undefined;
  return savedBySession.get(sessionId);
}

export function clearSessionScrolls(): void {
  savedBySession.clear();
}

/**
 * Computes the restored `scrollTop` given a saved snapshot and current DOM geometry.
 * Prefers the saved anchor element's relative offset when available, falling back to `scrollTop`.
 */
export function resolveRestoredScrollTop(
  saved: SavedScroll,
  anchorDelta?: { currentTop: number; containerTop: number; currentScrollTop: number },
): number {
  if (anchorDelta && saved.anchorOffset !== undefined) {
    return Math.max(0, anchorDelta.currentScrollTop + (anchorDelta.currentTop - anchorDelta.containerTop - saved.anchorOffset));
  }
  return Math.max(0, saved.scrollTop);
}

export const sessionScroll = {
  save: saveSessionScroll,
  load: loadSessionScroll,
  clear: clearSessionScrolls,
  resolveTop: resolveRestoredScrollTop,
};
