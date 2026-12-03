// One tooltip for every element with a `title`, mounted once at the page root, so no element
// needs its own. The desktop webview shows the native title tooltip late or not at all, so this
// layer shows the same bubble as InfoTip: a mouse resting on the element for TITLE_TIP_DELAY_MS,
// or keyboard focus on it. Touch shows nothing (a tap is not a hover). The text helpers live in
// lib/titleTip.ts.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { computePopoverPosition, getVisualViewportBox, type PopoverPosition } from "../ui/floating";
import { restoreTitle, stashTitle, tipText } from "../lib/titleTip";

/** How long the pointer rests on an element before its tooltip shows. */
export const TITLE_TIP_DELAY_MS = 400;

type Shown = { el: HTMLElement; text: string };

/** The nearest element with a tooltip text, from a pointer or focus target. */
function tipHost(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  return target.closest<HTMLElement>("[title],[data-tip]");
}

function focusVisible(el: HTMLElement): boolean {
  try {
    return el.matches(":focus-visible");
  } catch {
    return false;
  }
}

export function TitleTipLayer() {
  const [shown, setShown] = useState<Shown | null>(null);
  const [pos, setPos] = useState<PopoverPosition | null>(null);
  const bubbleRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    // The one element the tooltip is about: hovered (its title is moved aside) or focused.
    let current: { el: HTMLElement; hover: boolean } | null = null;
    let timer: number | undefined;

    const hide = () => {
      window.clearTimeout(timer);
      timer = undefined;
      setShown(null);
    };
    const end = () => {
      hide();
      if (current?.hover) restoreTitle(current.el);
      current = null;
    };
    const begin = (el: HTMLElement, hover: boolean) => {
      if (current?.el === el) {
        if (hover && !current.hover) {
          stashTitle(el);
          current.hover = true;
        }
        return;
      }
      end();
      if (hover) stashTitle(el);
      current = { el, hover };
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        timer = undefined;
        if (!current || current.el !== el || !el.isConnected) return;
        const text = tipText(el);
        if (text) setShown({ el, text });
      }, TITLE_TIP_DELAY_MS);
    };

    const onPointerOver = (e: PointerEvent) => {
      if (e.pointerType !== "mouse") return;
      const host = tipHost(e.target);
      if (host) {
        if (current?.hover) {
          if (current.el === host) return;
          if (current.el.contains(host) && !host.matches("button,a,input,select,textarea,[role='button'],[role='menuitem']")) {
            return;
          }
        }
        begin(host, true);
      } else if (current?.hover && !(e.target instanceof Node && current.el.contains(e.target))) {
        end();
      }
    };
    const onPointerOut = (e: PointerEvent) => {
      if (e.pointerType !== "mouse" || !current?.hover) return;
      const to = e.relatedTarget;
      if (to instanceof Node && current.el.contains(to)) return;
      end();
    };
    const onFocusIn = (e: FocusEvent) => {
      const el = e.target instanceof HTMLElement ? e.target : null;
      if (!el || !focusVisible(el)) return;
      const host = tipHost(el);
      if (host) begin(host, false);
    };
    const onFocusOut = (e: FocusEvent) => {
      if (current && !current.hover && e.target === current.el) end();
    };
    // A press or a scroll ends the tip; a hover stays marked, so the native tooltip is still held back.
    const onPress = () => hide();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
    };
    const onScroll = () => hide();

    document.addEventListener("pointerover", onPointerOver);
    document.addEventListener("pointerout", onPointerOut);
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", onFocusOut);
    document.addEventListener("pointerdown", onPress, true);
    document.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    return () => {
      document.removeEventListener("pointerover", onPointerOver);
      document.removeEventListener("pointerout", onPointerOut);
      document.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("focusout", onFocusOut);
      document.removeEventListener("pointerdown", onPress, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
      end();
    };
  }, []);

  useLayoutEffect(() => {
    if (!shown) {
      setPos(null);
      return;
    }
    const place = () => {
      const bubble = bubbleRef.current;
      if (!bubble) return;
      setPos(
        computePopoverPosition({
          anchor: shown.el.getBoundingClientRect(),
          bubble: { width: bubble.offsetWidth, height: bubble.offsetHeight },
          viewport: getVisualViewportBox(),
        }),
      );
    };
    place();
    const raf = requestAnimationFrame(place);
    return () => cancelAnimationFrame(raf);
  }, [shown]);

  useLayoutEffect(() => {
    const bubble = bubbleRef.current;
    if (!bubble) return;
    if (pos) {
      bubble.style.left = `${pos.left}px`;
      bubble.style.top = `${pos.top}px`;
      bubble.style.maxWidth = `${pos.maxWidth}px`;
      bubble.style.maxHeight = `${pos.maxHeight}px`;
      bubble.style.visibility = "";
      bubble.style.setProperty("--tip-arrow-left", `${pos.arrowLeft}px`);
    } else {
      bubble.style.left = "0px";
      bubble.style.top = "0px";
      bubble.style.maxWidth = `${Math.min(280, Math.max(120, getVisualViewportBox().width - 24))}px`;
      bubble.style.maxHeight = "";
      bubble.style.visibility = "hidden";
    }
  }, [pos, shown]);

  if (!shown || typeof document === "undefined") return null;
  return createPortal(
    <div
      ref={bubbleRef}
      role="tooltip"
      className={`info-tip-portal ${pos ? `place-${pos.placement}` : "measuring"}`}
    >
      {pos && <span className="info-tip-arrow" aria-hidden="true" />}
      <span className="info-tip-text">{shown.text}</span>
    </div>,
    document.body,
  );
}
