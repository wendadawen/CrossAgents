import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { restoreTitle, stashTitle, tipText } from "../lib/titleTip";
import { computePopoverPosition, getVisualViewportBox, type PopoverPosition } from "./floating";
import styles from "./Tooltip.module.css";

export const TITLE_TIP_DELAY_MS = 400;

type Shown = { anchor: HTMLElement; text: string };

const tipSelector = "[title], [data-tip], [data-tooltip]";

function tipHost(target: EventTarget | null) {
  return target instanceof Element ? target.closest<HTMLElement>(tipSelector) : null;
}

function textOf(anchor: HTMLElement) {
  return anchor.getAttribute("data-tooltip") ?? tipText(anchor);
}

const interactive = "button, a[href], input, select, textarea, summary, [role=button], [role=menuitem]";

/** The only page-level short-tip lifecycle, for explicit tips and ordinary title attributes. */
export function TooltipLayer() {
  const id = useId();
  const [shown, setShown] = useState<Shown | null>(null);
  const [pos, setPos] = useState<PopoverPosition | null>(null);
  const bubble = useRef<HTMLDivElement>(null);
  const close = useRef<() => void>(() => {});

  useEffect(() => {
    let anchor: HTMLElement | null = null;
    let focus: HTMLElement | undefined;
    let mode: "hover" | "focus" | "tap" | undefined;
    let timer: number | undefined;
    let hideTimer: number | undefined;
    let stashed: HTMLElement | null = null;
    let mousePoint: { x: number; y: number } | undefined;
    let hoverBlocked = false;

    const end = () => {
      window.clearTimeout(timer);
      window.clearTimeout(hideTimer);
      timer = undefined;
      if (stashed) restoreTitle(stashed);
      stashed = null;
      if (anchor?.hasAttribute("data-info-tip") && anchor instanceof HTMLButtonElement) {
        anchor.setAttribute("aria-expanded", "false");
      }
      if (focus) {
        const descriptions = (focus.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(value => value && value !== id);
        if (descriptions.length) focus.setAttribute("aria-describedby", descriptions.join(" "));
        else focus.removeAttribute("aria-describedby");
      }
      anchor = null;
      focus = undefined;
      mode = undefined;
      setShown(null);
    };
    close.current = end;

    const begin = (el: HTMLElement, nextMode: typeof mode, focused?: HTMLElement) => {
      const text = textOf(el);
      if (!text) return;
      end();
      anchor = el;
      mode = nextMode;
      if (nextMode === "hover" && el.hasAttribute("title")) {
        stashTitle(el);
        stashed = el;
      }
      const show = () => {
        if (!el.isConnected || anchor !== el) return;
        if (focused) {
          focus = focused;
          const existing = focused.getAttribute("aria-describedby");
          focused.setAttribute("aria-describedby", [existing, id].filter(Boolean).join(" "));
        }
        if (el.hasAttribute("data-info-tip") && el instanceof HTMLButtonElement) el.setAttribute("aria-expanded", "true");
        setShown({ anchor: el, text });
      };
      if (nextMode === "hover" && !el.hasAttribute("data-info-tip")) timer = window.setTimeout(show, TITLE_TIP_DELAY_MS);
      else show();
    };

    const onOver = (event: PointerEvent) => {
      if (event.pointerType !== "mouse") return;
      if (hoverBlocked && mousePoint && mousePoint.x === event.clientX && mousePoint.y === event.clientY) return;
      hoverBlocked = false;
      mousePoint = { x: event.clientX, y: event.clientY };
      if (bubble.current?.contains(event.target as Node)) {
        window.clearTimeout(hideTimer);
        return;
      }
      const host = tipHost(event.target);
      if (!host) return;
      if (host === anchor) {
        window.clearTimeout(hideTimer);
        return;
      }
      begin(host, "hover");
    };
    const onMove = (event: PointerEvent) => {
      if (event.pointerType !== "mouse") return;
      if (hoverBlocked) {
        // The new route may already be under the cursor, so no pointerover is required
        // for the first intentional movement on it.
        onOver(event);
      } else mousePoint = { x: event.clientX, y: event.clientY };
    };
    const onRouteChange = () => {
      // Replacing a page can produce pointerover without moving the physical mouse.
      // End the outgoing anchor and don't turn that boundary event into a new tip.
      hoverBlocked = !!mousePoint;
      end();
    };
    const onOut = (event: PointerEvent) => {
      if (event.pointerType !== "mouse" || mode !== "hover" || !anchor ||
        !(event.target instanceof Node) || !(anchor.contains(event.target) || bubble.current?.contains(event.target))) return;
      const next = event.relatedTarget;
      if (next instanceof Node && (anchor.contains(next) || bubble.current?.contains(next))) return;
      // Allow passage across the small gap to a hoverable bubble.
      window.clearTimeout(hideTimer);
      hideTimer = window.setTimeout(end, 150);
    };
    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof HTMLElement) || !target.matches(":focus-visible")) return;
      const child = target.querySelector<HTMLElement>(tipSelector);
      const host = tipHost(target) ?? (child?.closest(interactive) === target ? child : null);
      if (host) begin(host, "focus", target);
      else if (target !== focus) end();
    };
    const onFocusOut = (event: FocusEvent) => {
      if (mode === "focus" && event.target === focus) end();
    };
    const onPress = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element) || bubble.current?.contains(target)) return;
      const host = tipHost(target);
      if (host?.hasAttribute("data-info-tip")) return;
      if (event.pointerType === "touch" && host && !target.closest(interactive)) {
        if (anchor === host && mode === "tap") end();
        else begin(host, "tap");
      } else end();
    };
    const onClick = (event: MouseEvent) => {
      if (!(event.target instanceof Element)) return;
      const host = event.target.closest<HTMLElement>("[data-info-tip]");
      if (!host) return;
      event.preventDefault();
      event.stopPropagation();
      if (anchor === host && (mode === "tap" || mode === "focus")) end();
      else begin(host, "tap", document.activeElement === host ? host : undefined);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") end();
    };
    document.addEventListener("pointerover", onOver);
    document.addEventListener("pointermove", onMove);
    document.addEventListener("pointerout", onOut);
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", onFocusOut);
    document.addEventListener("pointerdown", onPress, true);
    document.addEventListener("click", onClick, true);
    document.addEventListener("keydown", onKey);
    window.addEventListener("hashchange", onRouteChange);
    return () => {
      document.removeEventListener("pointerover", onOver);
      document.removeEventListener("pointermove", onMove);
      document.removeEventListener("pointerout", onOut);
      document.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("focusout", onFocusOut);
      document.removeEventListener("pointerdown", onPress, true);
      document.removeEventListener("click", onClick, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("hashchange", onRouteChange);
      end();
    };
  }, [id]);

  useLayoutEffect(() => {
    if (!shown) {
      setPos(null);
      return;
    }
    const update = () => {
      const tip = bubble.current;
      const host = shown.anchor;
      if (!tip) return;
      const viewport = getVisualViewportBox();
      const anchor = host.getBoundingClientRect();
      if (!host.isConnected || host.closest("[inert]") || !anchor.width || !anchor.height ||
        anchor.bottom < viewport.offsetTop || anchor.top > viewport.offsetTop + viewport.height ||
        anchor.right < viewport.offsetLeft || anchor.left > viewport.offsetLeft + viewport.width) {
        close.current();
        return;
      }
      // Measure the natural height at the current viewport width, even after an IME resize.
      tip.style.maxWidth = `${Math.min(280, Math.max(0, viewport.width - 24))}px`;
      tip.style.maxHeight = "none";
      const next = computePopoverPosition({ anchor, bubble: { width: tip.offsetWidth, height: tip.offsetHeight }, viewport });
      tip.style.maxHeight = `${next.maxHeight}px`;
      setPos(next);
    };
    const viewport = window.visualViewport;
    const onScroll = (event: Event) => {
      if (event.target instanceof Node && bubble.current?.contains(event.target)) return;
      update();
    };
    update();
    const observer = new MutationObserver(() => {
      if (!shown.anchor.isConnected || shown.anchor.closest("[inert]")) close.current();
      else if (textOf(shown.anchor) !== shown.text) close.current();
    });
    observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["title", "data-tooltip", "inert"] });
    window.addEventListener("resize", update);
    window.addEventListener("scroll", onScroll, true);
    viewport?.addEventListener("resize", update);
    viewport?.addEventListener("scroll", update);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", onScroll, true);
      viewport?.removeEventListener("resize", update);
      viewport?.removeEventListener("scroll", update);
    };
  }, [shown]);

  if (!shown) return null;
  return createPortal(
    <div ref={bubble} id={id} role="tooltip" className={styles.tip}
      style={pos ? { left: pos.left, top: pos.top, maxWidth: pos.maxWidth, maxHeight: pos.maxHeight } : { left: 0, top: 0, visibility: "hidden" }}>
      {shown.text}
    </div>,
    document.body,
  );
}

/** Explicit explanation for an existing action. The action retains its own click behavior. */
export function Tooltip({ text, children }: { text: string; children: ReactNode }) {
  return <span className={styles.wrap} data-tooltip={text}>{children}</span>;
}
