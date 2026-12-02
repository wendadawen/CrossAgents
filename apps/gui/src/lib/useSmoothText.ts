import { useEffect, useRef, useState } from "react";
import { getPlatform } from "../platform";
import { advanceStreamLength } from "./streamingText";

/** Smoothly reveals newly arrived streaming text at display refresh rate while snapping history/completed turns immediately. */
export function useSmoothText(text: string, streaming: boolean): string {
  const [shownLen, setShownLen] = useState(() => text.length);
  const targetRef = useRef(text);
  targetRef.current = text;

  const immediate = !streaming || (typeof document !== "undefined" && document.hidden) || getPlatform().reducedMotion;
  const behind = !immediate && shownLen < text.length;

  useEffect(() => {
    if (immediate || shownLen > text.length) {
      if (shownLen !== text.length) setShownLen(text.length);
    }
  }, [immediate, text.length, shownLen]);

  useEffect(() => {
    if (!behind) return;
    let raf = 0;
    let lastTs = performance.now();
    const tick = (now: number) => {
      const dt = Math.max(1, now - lastTs);
      lastTs = now;
      const target = targetRef.current;
      let more = false;
      setShownLen((prev) => {
        const next = advanceStreamLength(target, prev, dt, true);
        more = next < target.length;
        return next;
      });
      if (more) raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [behind]);

  if (immediate || shownLen >= text.length) return text;
  return text.slice(0, shownLen);
}
