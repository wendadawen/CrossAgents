// The app's height on a phone is the height the person can see.
//
// When the soft keyboard comes up there are three ways a phone deals with the page:
// - Chrome on Android with `interactive-widget=resizes-content` (index.html) and the Android app,
//   whose content view is padded by the keyboard (apps/mobile MainActivity
//   fitPageToVisibleArea): the layout viewport itself gets shorter. `100%` already follows.
// - iOS Safari and anything else that ignores `interactive-widget`: the layout viewport keeps its
//   height and only the visual viewport shrinks, and the browser pans the page up to show the
//   input. That pan is what pushed the header under the status bar.
// So the shell takes its height from the visual viewport (`--app-height`), and any pan is undone:
// the header stays put, only the conversation gets shorter, and the composer sits on the keyboard.
// `ca-keyboard` on <html> says the keyboard is up, for what should step aside then (the tab bar,
// the home-indicator padding under the composer).

import { getInputMode } from "./input.ts";

/** Shorter than this share of the tallest height seen in this orientation: the keyboard is up. */
const KEYBOARD_SHARE = 0.8;

export function startPhoneViewport(): () => void {
  const vv = typeof window === "undefined" ? undefined : window.visualViewport;
  if (!vv) return () => {};
  const root = document.documentElement;
  let tallest = { portrait: 0, landscape: 0 };

  const apply = () => {
    // Pinch zoom also shrinks the visual viewport; that is not the keyboard, leave the page be.
    if (getInputMode() !== "touch" || Math.abs(vv.scale - 1) > 0.01) {
      root.style.removeProperty("--app-height");
      root.classList.remove("ca-keyboard");
      return;
    }
    const height = Math.round(vv.height);
    // Keyboard height can make a portrait window wider than it is tall. Use screen orientation.
    const landscape = window.screen.orientation?.type.startsWith("landscape") ??
      window.screen.width > window.screen.height;
    const side = landscape ? "landscape" : "portrait";
    // An orientation event can precede its viewport resize. Bound the baseline by the
    // new screen's height so stale portrait dimensions cannot mark landscape as a keyboard.
    const screenHeight = landscape
      ? Math.min(window.screen.width, window.screen.height)
      : Math.max(window.screen.width, window.screen.height);
    const full = Math.min(screenHeight, Math.max(height, Math.round(window.innerHeight)));
    tallest = { ...tallest, [side]: Math.max(tallest[side], full) };
    root.style.setProperty("--app-height", `${height}px`);
    root.classList.toggle("ca-keyboard", height < tallest[side] * KEYBOARD_SHARE);
    // Undo the browser's pan: the page is already as tall as what shows.
    if (window.scrollY !== 0 || window.scrollX !== 0) window.scrollTo(0, 0);
  };
  apply();
  vv.addEventListener("resize", apply);
  vv.addEventListener("scroll", apply);
  window.addEventListener("resize", apply);
  window.addEventListener("orientationchange", apply);
  return () => {
    vv.removeEventListener("resize", apply);
    vv.removeEventListener("scroll", apply);
    window.removeEventListener("resize", apply);
    window.removeEventListener("orientationchange", apply);
  };
}
