import { useLayoutEffect, type RefObject } from "react";
import { useOverlayViewport } from "./overlayStack";

/** Exposes the shared overlay's visible viewport as CSS layout inputs. */
export function useVisualViewport(region: RefObject<HTMLElement | null>, active: boolean) {
  const viewport = useOverlayViewport(active);

  useLayoutEffect(() => {
    const element = region.current;
    if (!active || !element) return;

    const { style } = element;
    style.setProperty("--overlay-viewport-top", `${viewport.offsetTop}px`);
    style.setProperty("--overlay-viewport-left", `${viewport.offsetLeft}px`);
    style.setProperty("--overlay-viewport-width", `${viewport.width}px`);
    style.setProperty("--overlay-viewport-height", `${viewport.height}px`);

    return () => {
      style.removeProperty("--overlay-viewport-top");
      style.removeProperty("--overlay-viewport-left");
      style.removeProperty("--overlay-viewport-width");
      style.removeProperty("--overlay-viewport-height");
    };
  }, [active, region, viewport]);
}
