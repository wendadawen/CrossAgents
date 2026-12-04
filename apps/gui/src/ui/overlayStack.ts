import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { dismissTopOverlay, isTopBackHandler, registerBackHandler } from "../lib/backStack.ts";
import { isImeEvent } from "../lib/ime.ts";
import { getVisualViewportBox } from "./floating.ts";

export type OverlayOptions = {
  active: boolean;
  region: RefObject<HTMLElement | null>;
  onClose: () => void;
  modal?: boolean;
  returnFocusRef?: RefObject<HTMLElement | null>;
  dismissSurface?: RefObject<HTMLElement | null>;
};

type Layer = {
  region: HTMLElement;
  modal: boolean;
  opener: HTMLElement | null;
  close: () => void;
  dismissSurface?: HTMLElement | null;
  previousZ: string;
};

const layers: Layer[] = [];
const covered = new Set<HTMLElement>();
const focusSelector = 'button, a[href], input, select, textarea, [tabindex], [contenteditable="true"]';
let pendingOpener: HTMLElement | null = null;
let touchOpener: { element: HTMLElement; at: number } | null = null;

// Some touch WebViews don't focus a button on tap. The initiating control is still
// available for focus restoration when an overlay doesn't have an explicit trigger ref.
if (typeof document !== "undefined") {
  document.addEventListener("pointerdown", event => {
    if (event.pointerType !== "touch" || !(event.target instanceof Element)) return;
    const element = event.target.closest<HTMLElement>(focusSelector);
    touchOpener = element ? { element, at: performance.now() } : null;
  }, true);
}

const top = () => layers.at(-1);

export function wrapFocusIndex(index: number, count: number, reverse: boolean): number {
  if (!count) return -1;
  if (index < 0) return reverse ? count - 1 : 0;
  return (index + count + (reverse ? -1 : 1)) % count;
}

function focusable(element: HTMLElement) {
  return element.isConnected && !element.closest('[inert], [hidden]') && !element.matches(':disabled') && element.getClientRects().length > 0;
}

function focusTargets(region: HTMLElement) {
  return [...region.querySelectorAll<HTMLElement>(focusSelector)].filter(el => el.tabIndex >= 0 && focusable(el) && getComputedStyle(el).visibility === "visible");
}

function focus(element: HTMLElement | null | undefined) {
  if (element && focusable(element)) element.focus({ preventScroll: true });
}

function initialFocus(layer: Layer) {
  // An input remains available on demand without summoning the keyboard on entrance.
  focus(focusTargets(layer.region).find(el => !el.matches('input, textarea, select, [contenteditable="true"]')) ?? layer.region);
}

function synchronizeInert() {
  for (const element of covered) element.inert = false;
  covered.clear();
  const layer = top();
  if (!layer || !layers.some(entry => entry.modal)) return;
  for (let child: Element = layer.region; child.parentElement; child = child.parentElement) {
    for (const sibling of child.parentElement.children) {
      if (sibling === child || sibling === layer.dismissSurface || !(sibling instanceof HTMLElement) || sibling.inert) continue;
      sibling.inert = true;
      covered.add(sibling);
    }
    if (child.parentElement === document.body) break;
  }
}

function onFocus(event: FocusEvent) {
  const layer = top();
  if (!layer || !isTopBackHandler(layer.close) || !layers.some(entry => entry.modal) || layer.region.contains(event.target as Node)) return;
  initialFocus(layer);
}

function onKey(event: KeyboardEvent) {
  const layer = top();
  if (!layer || event.defaultPrevented) return;
  if (event.key === "Escape") {
    // Keep Escape within the IME while composing; don't let bubble listeners dismiss a second layer.
    event.stopImmediatePropagation();
    if (!isImeEvent({ nativeEvent: event })) {
      event.preventDefault();
      if (!event.repeat) dismissTopOverlay();
    }
    return;
  }
  if (event.key !== "Tab" || !isTopBackHandler(layer.close) || !layers.some(entry => entry.modal)) return;
  const targets = focusTargets(layer.region);
  const active = document.activeElement as HTMLElement;
  const index = targets.indexOf(active);
  event.preventDefault();
  const next = targets[wrapFocusIndex(index, targets.length, event.shiftKey)] ?? layer.region;
  next.focus();
}

function installListeners() {
  window.addEventListener("keydown", onKey, true);
  document.addEventListener("focusin", onFocus);
}

/** A layer owns its focus region, opener and one close callback. Hardware Back uses the existing LIFO stack. */
export function useOverlay({ active, region, onClose, modal = false, returnFocusRef, dismissSurface }: OverlayOptions) {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const identity = useRef<Layer | null>(null);

  useLayoutEffect(() => {
    const element = region.current;
    if (!active || !element) return;
    if (!layers.length) installListeners();
    const activeElement = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const explicit = returnFocusRef?.current;
    const recentTouch = touchOpener && performance.now() - touchOpener.at < 1000 ? touchOpener.element : null;
    const opener = explicit ? (explicit.matches(focusSelector) ? explicit : explicit.querySelector<HTMLElement>(focusSelector)) :
      pendingOpener ?? recentTouch ?? (activeElement === document.body ? null : activeElement);
    pendingOpener = null;
    touchOpener = null;
    const layer: Layer = { region: element, modal, opener, dismissSurface: dismissSurface?.current, previousZ: element.style.zIndex, close: () => closeRef.current() };
    if (element.parentElement === document.body) {
      const zIndex = (node: HTMLElement) => Number.parseInt(getComputedStyle(node).zIndex, 10) || 0;
      const below = layers.filter(entry => entry.region.parentElement === document.body).map(entry => zIndex(entry.region));
      element.style.zIndex = String(Math.max(zIndex(element), ...below.map(value => value + 1)));
    }
    identity.current = layer;
    layers.push(layer);
    const unregister = registerBackHandler(layer.close);
    synchronizeInert();
    if (modal) initialFocus(layer);
    return () => {
      const wasTop = top() === layer;
      const restore = layer.region.contains(document.activeElement) || document.activeElement === document.body;
      unregister();
      layers.splice(layers.indexOf(layer), 1);
      identity.current = null;
      element.style.zIndex = layer.previousZ;
      synchronizeInert();
      if (wasTop && restore) pendingOpener = opener;
      queueMicrotask(() => {
        pendingOpener = null;
        if (!wasTop || !restore) return;
        const current = top();
        if (current && !current.region.contains(opener)) {
          if (!current.region.contains(document.activeElement) && current.modal) initialFocus(current);
        } else if (!current || !current.region.contains(document.activeElement)) {
          if (document.activeElement === document.body || layer.region.contains(document.activeElement)) focus(opener);
        }
      });
      if (!layers.length) {
        window.removeEventListener("keydown", onKey, true);
        document.removeEventListener("focusin", onFocus);
      }
    };
  }, [active, modal, region, returnFocusRef, dismissSurface]);

  const isTop = useCallback(() => identity.current !== null && isTopBackHandler(identity.current.close), []);
  return { isTop };
}

/** Screen coordinates of the visible viewport, including visual-only keyboard movement. */
export function useOverlayViewport(active: boolean) {
  const [viewport, setViewport] = useState(getVisualViewportBox);
  useLayoutEffect(() => {
    if (!active) return;
    const update = () => setViewport(getVisualViewportBox());
    const vv = window.visualViewport;
    update();
    window.addEventListener("resize", update);
    vv?.addEventListener("resize", update);
    vv?.addEventListener("scroll", update);
    return () => {
      window.removeEventListener("resize", update);
      vv?.removeEventListener("resize", update);
      vv?.removeEventListener("scroll", update);
    };
  }, [active]);
  return viewport;
}
