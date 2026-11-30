// Where a floating layer (menu, tooltip) goes: next to its anchor, never outside the viewport.

export type Box = { top: number; left: number; width: number; height: number };
export type Placement = { top: number; left: number; side: "below" | "above" };

/**
 * `align: "end"` lines the layer's right edge up with the anchor's, "start" the left edges.
 * Below the anchor by default; above it when there is no room below and more room above.
 * The result is clamped so the layer stays `margin` inside the viewport.
 */
export function placeFloating(
  anchor: Box,
  size: { width: number; height: number },
  viewport: { width: number; height: number },
  opts: { align?: "start" | "end"; gap?: number; margin?: number; prefer?: "below" | "above" } = {},
): Placement {
  const { align = "start", gap = 4, margin = 8, prefer = "below" } = opts;
  const below = anchor.top + anchor.height + gap;
  const above = anchor.top - gap - size.height;
  const roomBelow = viewport.height - margin - below - size.height;
  const roomAbove = above - margin;
  const useBelow = prefer === "below" ? roomBelow >= 0 || roomBelow >= roomAbove : !(roomAbove >= 0 || roomAbove >= roomBelow);
  const top = clamp(useBelow ? below : above, margin, viewport.height - margin - size.height);
  const rawLeft = align === "end" ? anchor.left + anchor.width - size.width : anchor.left;
  const left = clamp(rawLeft, margin, viewport.width - margin - size.width);
  return { top, left, side: useBelow ? "below" : "above" };
}

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(v, Math.max(min, max)));
}
