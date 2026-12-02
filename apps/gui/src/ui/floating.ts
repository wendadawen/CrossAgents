// Where a floating layer (menu, tooltip) goes: next to its anchor, never outside the visual viewport.

export type Box = { top: number; left: number; width: number; height: number };
export type ViewportBox = { width: number; height: number; offsetLeft?: number; offsetTop?: number };
export type Placement = { top: number; left: number; maxWidth: number; maxHeight: number; side: "below" | "above" };

/** Reads the visible area (visualViewport when available) so overlays stay clear of mobile IME keyboards. */
export function getVisualViewportBox(): Required<ViewportBox> {
  if (typeof window === "undefined") return { width: 1440, height: 900, offsetLeft: 0, offsetTop: 0 };
  const vv = window.visualViewport;
  const fallbackHeight = typeof document !== "undefined" ? document.documentElement.clientHeight : 900;
  return {
    width: vv?.width ?? window.innerWidth,
    height: vv?.height ?? (fallbackHeight || 900),
    offsetLeft: vv?.offsetLeft ?? 0,
    offsetTop: vv?.offsetTop ?? 0,
  };
}

/**
 * `align: "end"` lines the layer's right edge up with the anchor's, "start" the left edges.
 * Below the anchor by default; above it when there is no room below and more room above.
 * The result is clamped so the layer stays `margin` inside the viewport on both axes.
 */
export function placeFloating(
  anchor: Box,
  size: { width: number; height: number },
  viewport: ViewportBox,
  opts: { align?: "start" | "end"; gap?: number; margin?: number; prefer?: "below" | "above" } = {},
): Placement {
  const { align = "start", gap = 4, margin = 8, prefer = "below" } = opts;
  const vLeft = viewport.offsetLeft ?? 0;
  const vTop = viewport.offsetTop ?? 0;
  const minLeft = vLeft + margin;
  const minTop = vTop + margin;
  const maxWidth = Math.max(0, viewport.width - margin * 2);
  const effectiveWidth = Math.min(size.width, maxWidth);

  const spaceBelow = Math.max(0, vTop + viewport.height - margin - (anchor.top + anchor.height + gap));
  const spaceAbove = Math.max(0, anchor.top - gap - minTop);
  const useBelow =
    prefer === "below"
      ? spaceBelow >= size.height || spaceBelow >= spaceAbove
      : !(spaceAbove >= size.height || spaceAbove >= spaceBelow);

  const availableHeight = Math.max(0, useBelow ? spaceBelow : spaceAbove);
  const maxHeight = availableHeight > 0 ? availableHeight : Math.max(0, viewport.height - margin * 2);
  const effectiveHeight = Math.min(size.height, maxHeight);

  const rawTop = useBelow ? anchor.top + anchor.height + gap : anchor.top - gap - effectiveHeight;
  const top = clamp(rawTop, minTop, vTop + viewport.height - margin - effectiveHeight);
  const rawLeft = align === "end" ? anchor.left + anchor.width - effectiveWidth : anchor.left;
  const left = clamp(rawLeft, minLeft, vLeft + viewport.width - margin - effectiveWidth);
  return { top, left, maxWidth, maxHeight, side: useBelow ? "below" : "above" };
}

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(v, Math.max(min, max)));
}

export type PopoverPosition = {
  left: number;
  top: number;
  maxWidth: number;
  maxHeight: number;
  placement: "top" | "bottom";
  arrowLeft: number;
};

/**
 * Computes fixed visual-viewport coordinates for a compact floating popover so it stays
 * clamped inside narrow mobile viewports (including open IME keyboards) and flips above
 * the anchor near the bottom edge.
 */
export function computePopoverPosition({
  anchor,
  bubble,
  viewport,
  margin = 12,
  gap = 8,
}: {
  anchor: Box;
  bubble: { width: number; height: number };
  viewport: ViewportBox;
  margin?: number;
  gap?: number;
}): PopoverPosition {
  const vLeft = viewport.offsetLeft ?? 0;
  const vTop = viewport.offsetTop ?? 0;
  const safeH = Math.max(4, Math.min(margin, Math.floor(viewport.width / 8)));
  const availableWidth = Math.max(120, viewport.width - safeH * 2);
  const maxWidth = Math.min(280, availableWidth);
  const effectiveWidth = bubble.width > 0 ? Math.min(bubble.width, maxWidth) : maxWidth;

  const anchorCenterX = anchor.left + anchor.width / 2;
  const rawLeft = anchorCenterX - effectiveWidth / 2;
  const minLeft = vLeft + safeH;
  const maxLeft = Math.max(minLeft, vLeft + viewport.width - safeH - effectiveWidth);
  const left = Math.round(Math.max(minLeft, Math.min(maxLeft, rawLeft)));

  const safeV = Math.max(4, Math.min(margin, Math.floor(viewport.height / 8)));
  const anchorBottom = anchor.top + anchor.height;
  const spaceBelow = Math.max(0, vTop + viewport.height - safeV - anchorBottom - gap);
  const spaceAbove = Math.max(0, anchor.top - gap - (vTop + safeV));
  const placement: PopoverPosition["placement"] =
    bubble.height > spaceBelow && spaceAbove > spaceBelow ? "top" : "bottom";

  const availableHeight = placement === "bottom" ? spaceBelow : spaceAbove;
  const maxHeight = Math.round(Math.max(48, Math.min(viewport.height - safeV * 2, availableHeight)));
  const effectiveHeight = Math.min(bubble.height, maxHeight);

  const rawTop =
    placement === "bottom"
      ? anchorBottom + gap
      : anchor.top - gap - effectiveHeight;
  const minTop = vTop + safeV;
  const maxTop = Math.max(minTop, vTop + viewport.height - safeV - effectiveHeight);
  const top = Math.round(Math.max(minTop, Math.min(maxTop, rawTop)));

  const arrowEdge = Math.min(12, effectiveWidth / 4);
  const arrowLeft = Math.round(
    Math.max(arrowEdge, Math.min(effectiveWidth - arrowEdge, anchorCenterX - left)),
  );

  return { left, top, maxWidth, maxHeight, placement, arrowLeft };
}
