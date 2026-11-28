export type RectBox = {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
};

export type SizeBox = {
  width: number;
  height: number;
};

export type PopoverPlacement = "top" | "bottom";

export type PopoverPosition = {
  left: number;
  top: number;
  maxWidth: number;
  placement: PopoverPlacement;
  arrowLeft: number;
};

/**
 * Computes fixed viewport coordinates for a compact floating popover so it stays
 * clamped inside narrow mobile viewports and flips above the anchor near the bottom edge.
 */
export function computePopoverPosition({
  anchor,
  bubble,
  viewport,
  margin = 12,
  gap = 8,
}: {
  anchor: RectBox;
  bubble: SizeBox;
  viewport: SizeBox;
  margin?: number;
  gap?: number;
}): PopoverPosition {
  const safeH = Math.max(4, Math.min(margin, Math.floor(viewport.width / 8)));
  const availableWidth = Math.max(120, viewport.width - safeH * 2);
  const maxWidth = Math.min(280, availableWidth);
  const effectiveWidth = bubble.width > 0 ? Math.min(bubble.width, maxWidth) : maxWidth;

  const anchorCenterX = anchor.left + anchor.width / 2;
  const rawLeft = anchorCenterX - effectiveWidth / 2;
  const maxLeft = Math.max(safeH, viewport.width - safeH - effectiveWidth);
  const left = Math.round(Math.max(safeH, Math.min(maxLeft, rawLeft)));

  const safeV = Math.max(4, Math.min(margin, Math.floor(viewport.height / 8)));
  const spaceBelow = viewport.height - safeV - anchor.bottom - gap;
  const spaceAbove = anchor.top - gap - safeV;
  const placement: PopoverPlacement =
    bubble.height > spaceBelow && spaceAbove > spaceBelow ? "top" : "bottom";

  const rawTop =
    placement === "bottom"
      ? anchor.bottom + gap
      : anchor.top - gap - bubble.height;
  const maxTop = Math.max(safeV, viewport.height - safeV - bubble.height);
  const top = Math.round(Math.max(safeV, Math.min(maxTop, rawTop)));

  const arrowEdge = Math.min(12, effectiveWidth / 4);
  const arrowLeft = Math.round(
    Math.max(arrowEdge, Math.min(effectiveWidth - arrowEdge, anchorCenterX - left)),
  );

  return { left, top, maxWidth, placement, arrowLeft };
}
