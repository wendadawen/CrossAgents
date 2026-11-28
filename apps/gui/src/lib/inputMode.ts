export type MediaQueryMatch = { matches: boolean };

/** Detects touch-primary environments (`(pointer: coarse)`) purely without DOM side effects. */
export function isCoarsePointer(
  matchMedia?: (query: string) => MediaQueryMatch | undefined,
): boolean {
  const query = matchMedia ?? (typeof window !== "undefined" ? window.matchMedia?.bind(window) : undefined);
  if (!query) return false;
  try {
    return Boolean(query("(pointer: coarse)")?.matches);
  } catch {
    return false;
  }
}
