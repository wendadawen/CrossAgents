// The text a `title` tooltip shows, and how the page keeps the native tooltip from doubling it.
// While the pointer rests on an element its `title` moves to `data-tip` (so the native tooltip has
// nothing to show) and moves back when the pointer leaves; keyboard focus leaves `title` alone, so
// the name a screen reader reads stays. Pure over a minimal element, tested in titleTip.test.ts.

export type TipElement = {
  getAttribute(name: string): string | null;
  setAttribute(name: string, value: string): void;
  removeAttribute(name: string): void;
  hasAttribute(name: string): boolean;
};

/** The tooltip text of an element: its `title`, or the one moved aside while hovered. */
export function tipText(el: TipElement): string {
  return el.getAttribute("title") || el.getAttribute("data-tip") || "";
}

/** Moves `title` to `data-tip`, so the native tooltip is not shown while the pointer is on it. */
export function stashTitle(el: TipElement): void {
  const title = el.getAttribute("title");
  if (title === null) return;
  el.setAttribute("data-tip", title);
  el.removeAttribute("title");
}

/** Puts a moved `title` back. A `title` set meanwhile (by a re-render) is the newer one and stays. */
export function restoreTitle(el: TipElement): void {
  if (!el.hasAttribute("data-tip")) return;
  if (!el.hasAttribute("title")) el.setAttribute("title", el.getAttribute("data-tip") ?? "");
  el.removeAttribute("data-tip");
}
