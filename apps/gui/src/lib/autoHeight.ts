import { useLayoutEffect, type RefObject } from "react";

/** The height a textarea should have for `content` pixels of text, or null when it already has it. */
export function fitHeight(content: number, current: number, max: number): number | null {
  const next = Math.min(Math.ceil(content), max);
  return Math.abs(next - current) < 1 ? null : next;
}

export interface ScrollState {
  top: number;
  height: number;
  client: number;
}

/** Someone this close to the end of the conversation is following it. */
export const AT_BOTTOM = 60;

export function atBottom(s: ScrollState): boolean {
  return s.height - s.top - s.client < AT_BOTTOM;
}

/**
 * Where the conversation scrolls to after the input beside it changed height: a person at the
 * bottom stays at the bottom, anyone else keeps the same top line (so what they see does not move).
 */
export function keepScroll(before: ScrollState, after: { height: number; client: number }): number {
  if (atBottom(before)) return Math.max(0, after.height - after.client);
  return before.top;
}

/** The text's height, measured on an off-screen copy so the real input never collapses to `auto` and back. */
function measure(el: HTMLTextAreaElement): number {
  const probe = el.cloneNode(false) as HTMLTextAreaElement;
  probe.value = el.value;
  probe.placeholder = "";
  probe.removeAttribute("id");
  probe.setAttribute("aria-hidden", "true");
  probe.tabIndex = -1;
  Object.assign(probe.style, {
    position: "absolute",
    visibility: "hidden",
    pointerEvents: "none",
    height: "0px",
    minHeight: "0px",
    width: `${el.offsetWidth}px`,
    overflow: "hidden",
  });
  (el.parentElement ?? document.body).appendChild(probe);
  const h = probe.scrollHeight;
  probe.remove();
  return h;
}

function scroller(el: HTMLElement): HTMLElement | null {
  return el.closest("section")?.querySelector<HTMLElement>(".convo") ?? null;
}

/**
 * Sizes a textarea to its text (up to `max`), touching the style only when the height really
 * changes, and keeping the conversation beside it steady when it does.
 */
export function useAutoHeight(ref: RefObject<HTMLTextAreaElement | null>, max: number, deps: unknown[]) {
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    function resize(input: HTMLTextAreaElement) {
      const next = fitHeight(measure(input), input.offsetHeight, max);
      if (next === null) return;
      const convo = scroller(input);
      const before = convo && { top: convo.scrollTop, height: convo.scrollHeight, client: convo.clientHeight };
      input.style.height = `${next}px`;
      if (convo && before) {
        const to = keepScroll(before, { height: convo.scrollHeight, client: convo.clientHeight });
        if (Math.abs(convo.scrollTop - to) >= 1) convo.scrollTop = to;
      }
    }
    resize(el);
    let width = el.offsetWidth;
    const observer = new ResizeObserver(() => {
      if (el.offsetWidth === width) return;
      width = el.offsetWidth;
      resize(el);
    });
    observer.observe(el);
    return () => observer.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
}
