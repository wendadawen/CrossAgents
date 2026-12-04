import { useLayoutEffect, type RefObject } from "react";

/** The height a textarea should have for `content` pixels of text, or null when it already has it. */
export function fitHeight(content: number, current: number, max: number): number | null {
  const next = Math.min(Math.ceil(content), max);
  return Math.abs(next - current) < 1 ? null : next;
}

/** The text's height, measured on an off-screen copy so the real input never collapses to `auto` and back. */
function measure(el: HTMLTextAreaElement): number {
  const probe = el.cloneNode(false) as HTMLTextAreaElement;
  probe.value = el.value;
  probe.placeholder = "";
  probe.removeAttribute("id");
  probe.removeAttribute("autofocus");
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

/** Sizes a textarea to its text (up to `max`) without moving neighboring elements directly. */
export function useAutoHeight(ref: RefObject<HTMLTextAreaElement | null>, max: number, deps: unknown[]) {
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    function resize(input: HTMLTextAreaElement) {
      const next = fitHeight(measure(input), input.offsetHeight, max);
      if (next === null) return;
      input.style.height = `${next}px`;
    }
    resize(el);
    let width = el.offsetWidth;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (el.offsetWidth === width || frame) return;
      // A width change can rewrap the draft. Do the textarea's next measurement before
      // the next layout, outside its own observer delivery, to avoid a resize feedback loop.
      frame = requestAnimationFrame(() => {
        frame = 0;
        width = el.offsetWidth;
        resize(el);
      });
    });
    observer.observe(el);
    // A text-size preference can change wrapping without changing the textarea width.
    const typography = new MutationObserver(() => resize(el));
    typography.observe(document.documentElement, { attributes: true, attributeFilter: ["data-font-size"] });
    return () => {
      typography.disconnect();
      observer.disconnect();
      if (frame) cancelAnimationFrame(frame);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
}
