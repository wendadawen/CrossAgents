// Pure adaptive reveal stepper for live streaming assistant text.
// Zero DOM/React imports so it runs directly under `node --test`.

const FRAME_MS = 16.67;

/**
 * Computes the next visible UTF-16 length when smoothly catching up `currentLen` toward `target.length`.
 * - Non-streaming or already caught up: snaps immediately to `target.length`.
 * - Small bursts glide across 2–6 frames; large backlogs accelerate proportionally so output never lags behind.
 * - Never slices through a UTF-16 surrogate pair (emoji / supplementary CJK).
 */
export function advanceStreamLength(
  target: string,
  currentLen: number,
  elapsedMs: number,
  streaming: boolean,
): number {
  const goal = target.length;
  if (!streaming || currentLen >= goal) return goal;
  const gap = goal - currentLen;
  const frameScale = Math.max(0.5, Math.min(4, elapsedMs / FRAME_MS));
  const step = Math.max(1, Math.ceil(Math.max(2, gap * 0.22) * frameScale));
  let next = Math.min(goal, currentLen + step);
  if (next < goal) {
    const code = target.charCodeAt(next - 1);
    if (code >= 0xd800 && code <= 0xdbff) next += 1;
  }
  return Math.min(goal, next);
}
