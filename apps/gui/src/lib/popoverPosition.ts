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

export type ViewportSizeBox = SizeBox & {
  offsetLeft?: number;
  offsetTop?: number;
};

export type PopoverPlacement = "top" | "bottom";

export type PopoverPosition = {
  left: number;
  top: number;
  maxWidth: number;
  maxHeight: number;
  placement: PopoverPlacement;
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
  anchor: RectBox;
  bubble: SizeBox;
  viewport: ViewportSizeBox;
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
  const spaceBelow = Math.max(0, vTop + viewport.height - safeV - anchor.bottom - gap);
  const spaceAbove = Math.max(0, anchor.top - gap - (vTop + safeV));
  const placement: PopoverPlacement =
    bubble.height > spaceBelow && spaceAbove > spaceBelow ? "top" : "bottom";

  const availableHeight = placement === "bottom" ? spaceBelow : spaceAbove;
  const maxHeight = Math.round(Math.max(48, Math.min(viewport.height - safeV * 2, availableHeight)));
  const effectiveHeight = Math.min(bubble.height, maxHeight);

  const rawTop =
    placement === "bottom"
      ? anchor.bottom + gap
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
