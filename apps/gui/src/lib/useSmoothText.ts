import { useEffect, useRef, useState } from "react";
import { getPlatform } from "../platform/index.ts";
import { stepSmoothFrame } from "./streamingText.ts";

/** Smoothly reveals newly arrived streaming text at display refresh rate while snapping history/completed turns immediately. */
export function useSmoothText(text: string, streaming: boolean): string {
  const [shownLen, setShownLen] = useState(() => text.length);
  const shownRef = useRef(text.length);
  const targetRef = useRef(text);
  const rafRef = useRef(0);
  targetRef.current = text;

  const immediate = !streaming || (typeof document !== "undefined" && document.hidden) || getPlatform().reducedMotion;
  const behind = !immediate && shownLen < text.length;

  useEffect(() => {
    if (immediate || shownRef.current > text.length) {
      if (shownRef.current !== text.length || shownLen !== text.length) {
        shownRef.current = text.length;
        setShownLen(text.length);
      }
    }
  }, [immediate, text.length, shownLen]);

  useEffect(() => {
    if (!behind) {
      if (rafRef.current) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
      }
      return;
    }
    if (rafRef.current) return;
    let lastTs = performance.now();
    const tick = (now: number) => {
      rafRef.current = 0;
      const dt = Math.max(1, now - lastTs);
      lastTs = now;
      if (stepSmoothFrame(targetRef.current, shownRef, dt, setShownLen)) {
        rafRef.current = requestAnimationFrame(tick);
      }
    };
    rafRef.current = requestAnimationFrame(tick);
  }, [behind, text.length]);

  useEffect(
    () => () => {
      if (rafRef.current) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
      }
    },
    [],
  );

  if (immediate || shownLen >= text.length) return text;
  return text.slice(0, shownLen);
}
