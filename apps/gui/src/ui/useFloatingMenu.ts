import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useOverlay } from "./overlayStack";
import { getVisualViewportBox, placeFloating, type Placement } from "./floating.ts";

export function useFloatingMenu({
  open,
  anchorRef,
  menuRef,
  align,
  prefer,
  maxHeightCap,
  onClose,
  onAfterOpen,
  returnFocusRef = anchorRef,
  layoutKey,
}: {
  open: boolean;
  anchorRef: RefObject<HTMLElement | null>;
  menuRef: RefObject<HTMLElement | null>;
  align: "start" | "end";
  prefer: "below" | "above";
  maxHeightCap?: number;
  onClose: () => void;
  onAfterOpen?: () => void;
  returnFocusRef?: RefObject<HTMLElement | null>;
  layoutKey: number;
}) {
  const [place, setPlace] = useState<Placement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const onAfterOpenRef = useRef(onAfterOpen);
  onAfterOpenRef.current = onAfterOpen;

  const layer = useOverlay({ active: open, region: menuRef, onClose, returnFocusRef });
  const isTop = layer.isTop;

  const reposition = useCallback(() => {
    const anchor = anchorRef.current;
    const menu = menuRef.current;
    if (!anchor || !menu) return;
    const r = anchor.getBoundingClientRect();
    const vv = getVisualViewportBox();
    if (r.bottom < vv.offsetTop || r.top > vv.offsetTop + vv.height || r.right < vv.offsetLeft || r.left > vv.offsetLeft + vv.width) {
      onCloseRef.current();
      return;
    }
    const options = menu.querySelector<HTMLElement>(".menu-options");
    const naturalHeight = menu.scrollHeight + (options ? Math.max(0, options.scrollHeight - options.clientHeight) : 0);
    const height = maxHeightCap ? Math.min(naturalHeight, maxHeightCap) : naturalHeight;
    const next = placeFloating(
      { top: r.top, left: r.left, width: r.width, height: r.height },
      { width: menu.offsetWidth, height },
      vv,
      { align, gap: 6, margin: 8, prefer },
    );
    setPlace((old) =>
      old && old.top === next.top && old.left === next.left && old.maxWidth === next.maxWidth && old.maxHeight === next.maxHeight && old.side === next.side
        ? old
        : next,
    );
  }, [anchorRef, menuRef, align, prefer, maxHeightCap]);

  useLayoutEffect(() => {
    if (!open) {
      setPlace(null);
      return;
    }
    reposition();
  }, [open, reposition, layoutKey]);

  const placed = place !== null;
  useEffect(() => {
    if (open && placed) onAfterOpenRef.current?.();
  }, [open, placed]);

  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!isTop()) return;
      const target = e.target as Node;
      if (anchorRef.current?.contains(target) || menuRef.current?.contains(target)) return;
      onCloseRef.current();
    };
    let frame = 0;
    const follow = (e: Event) => {
      if (e.target instanceof Node && menuRef.current?.contains(e.target)) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(reposition);
    };
    const vv = window.visualViewport;
    document.addEventListener("pointerdown", away);
    window.addEventListener("resize", follow);
    window.addEventListener("scroll", follow, true);
    vv?.addEventListener("resize", follow);
    vv?.addEventListener("scroll", follow);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("pointerdown", away);
      window.removeEventListener("resize", follow);
      window.removeEventListener("scroll", follow, true);
      vv?.removeEventListener("resize", follow);
      vv?.removeEventListener("scroll", follow);
    };
  }, [open, anchorRef, menuRef, reposition, isTop]);

  return place;
}
